//! One round of work: post what is due, look for new videos, and make new shorts.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::{DateTime, Duration as Span, Utc};

use crate::config::{Config, Platform};
use crate::platforms::{PostError, Uploader};
use crate::schedule::{MOST_PER_RUN, local_day, to_post_now};
use crate::state::{Clip, MAX_TRIES, Post, PostStatus, State, Video, VideoStatus};
use crate::studio::Studio;
use crate::tools::say;
use crate::youtube::{Trouble, address, id_in};

const DOWNLOADS: &str = "downloads";
pub const VIDEO_FILES: [&str; 5] = ["mp4", "mov", "mkv", "webm", "avi"];

pub struct Engine<'a> {
    pub config: &'a Config,
    pub state: State,
    pub uploaders: Vec<Box<dyn Uploader + 'a>>,
    pub studio: Box<dyn Studio + 'a>,
    /// What time it is. Tests let whole days pass in a moment.
    pub clock: Box<dyn Fn() -> DateTime<Utc> + 'a>,
    /// The pause between two uploads to the same platform.
    pub gap: Duration,
    /// No new video is started after this much time.
    pub time_for_making: Duration,
    /// Problems that were not reported yet today.
    pub problems: Vec<String>,
}

impl Engine<'_> {
    pub fn round(&mut self) -> Result<()> {
        let started = Instant::now();
        let now = (self.clock)();
        self.state.started.get_or_insert(now);
        self.look_after_old_posts();
        self.look_after_lost_files();
        self.check_yesterday();

        // Posting comes first; making new shorts can take a while.
        let mut missing = self.due_now();
        self.post(&mut missing)?;
        self.find_videos()?;
        self.make_shorts(started)?;
        // Now there may be shorts for what could not be posted before.
        self.post(&mut missing)?;

        if missing.values().any(|count| *count > 0) && self.shortest_stock() == 0 {
            self.problem("stock", "There are no finished shorts left to post.");
        }
        // An old login only matters when YouTube does not work without it either.
        if self.state.failures > 0
            && let Some(warning) = self.studio.warning()
        {
            self.problem("login", &warning);
        }
        self.remove_finished();
        self.state.forget_old((self.clock)(), &self.config.platforms());
        self.save()
    }

    fn save(&self) -> Result<()> {
        self.state.save(&self.config.state_file())
    }

    /// Reports a problem, but each kind only once a day.
    fn problem(&mut self, kind: &str, text: &str) {
        say(format!("PROBLEM: {text}"));
        let today = local_day((self.clock)(), &self.config.posting);
        if self.state.reported.insert(kind.to_string(), today) != Some(today) {
            self.problems.push(text.to_string());
        }
    }

    fn file_of(&self, clip: &Clip) -> PathBuf {
        self.config.clips_folder().join(format!("{}.mp4", clip.id))
    }

    // ------------------------------------------------------------ looking back

    /// An upload that never ended may or may not be public. Posting it again could show it twice,
    /// so it is left alone.
    fn look_after_old_posts(&mut self) {
        for clip in &mut self.state.clips {
            for (platform, post) in &mut clip.posts {
                if post.status == PostStatus::Uploading {
                    say(format!("{platform}: the upload of \"{}\" was interrupted.", clip.title));
                    post.status = PostStatus::GaveUp;
                    post.error = "interrupted while uploading".into();
                }
            }
        }
    }

    /// Shorts whose files are gone (GitHub does not keep them forever) cannot be posted any more.
    fn look_after_lost_files(&mut self) {
        let platforms = self.config.platforms();
        let now = (self.clock)();
        let mut lost: BTreeSet<String> = BTreeSet::new();
        let folder = self.config.clips_folder();
        for clip in &mut self.state.clips {
            if clip.finished(&platforms) || folder.join(format!("{}.mp4", clip.id)).exists() {
                continue;
            }
            lost.insert(clip.video_id.clone());
            for platform in platforms.iter().filter(|p| clip.wanted_on(**p)).collect::<Vec<_>>() {
                clip.posts.insert(*platform, gave_up(now, "the file was lost"));
            }
        }
        for id in lost {
            say(format!("The finished shorts of video {id} are gone."));
            let was_posted = |clip: &Clip| clip.video_id == id && clip.posted().next().is_some();
            if self.state.clips.iter().any(was_posted) {
                continue;
            }
            // Nothing of it was ever public, so it can simply be made again.
            self.state.clips.retain(|clip| clip.video_id != id);
            if let Some(video) = self.state.videos.get_mut(&id) {
                video.status = VideoStatus::Waiting;
                video.used = None;
            }
        }
    }

    fn check_yesterday(&mut self) {
        let posting = &self.config.posting;
        let today = local_day((self.clock)(), posting);
        let Some(yesterday) = today.pred_opt() else { return };
        // The first day may have started late.
        let first = self.state.started.map_or(today, |time| local_day(time, posting));
        if first >= yesterday {
            return;
        }
        let short: Vec<String> = self
            .config
            .platforms()
            .into_iter()
            .map(|p| (p, self.state.posted_on(p, yesterday, posting.timezone)))
            .filter(|(_, count)| *count < posting.minimum_per_day)
            .map(|(platform, count)| format!("{platform} {count}"))
            .collect();
        if !short.is_empty() {
            let wanted = posting.minimum_per_day;
            self.problem(
                "yesterday",
                &format!("Fewer than {wanted} shorts were posted yesterday: {}.", short.join(", ")),
            );
        }
    }

    // ------------------------------------------------------------ posting

    fn due_now(&self) -> BTreeMap<Platform, u32> {
        let now = (self.clock)();
        let posting = &self.config.posting;
        let today = local_day(now, posting);
        self.uploaders
            .iter()
            .map(|uploader| uploader.platform())
            .map(|platform| {
                let posted = self.state.posted_on(platform, today, posting.timezone);
                let due = if self.config.practice {
                    1
                } else {
                    to_post_now(now, posted, posting.per_day(platform), posting)
                };
                (platform, due.min(MOST_PER_RUN))
            })
            .collect()
    }

    /// Posts up to `missing` shorts on each platform, and counts them off.
    fn post(&mut self, missing: &mut BTreeMap<Platform, u32>) -> Result<()> {
        for index in 0..self.uploaders.len() {
            let platform = self.uploaders[index].platform();
            let key = platform.to_string();
            let mut failures = 0;
            let mut first = true;
            while missing.get(&platform).is_some_and(|count| *count > 0) {
                if let Some(pause) = self.state.paused(&key, (self.clock)()) {
                    let until = pause.until.with_timezone(&self.config.posting.timezone);
                    say(format!(
                        "{platform}: waiting until {} ({})",
                        until.format("%d %b %H:%M"),
                        pause.why
                    ));
                    break;
                }
                let Some(next) = self.next_clip(platform) else {
                    say(format!("{platform}: no finished short to post."));
                    break;
                };
                if first {
                    // Also makes sure nothing goes out on somebody else's account.
                    if let Err(error) = self.uploaders[index].account() {
                        self.stop_platform(platform, &error);
                        break;
                    }
                } else {
                    thread::sleep(self.gap);
                }
                first = false;
                if self.post_one(index, next)? {
                    *missing.entry(platform).or_default() -= 1;
                } else {
                    failures += 1;
                    if failures == 2 {
                        let until = (self.clock)() + Span::minutes(50);
                        self.state.pause(&key, until, "two uploads in a row did not work");
                    }
                }
            }
        }
        self.save()
    }

    /// The oldest short this platform has not had yet, but if possible not one from the same video
    /// as the last one there.
    fn next_clip(&self, platform: Platform) -> Option<usize> {
        let last_video = self
            .state
            .clips
            .iter()
            .filter_map(|clip| Some((clip.posts.get(&platform)?, clip)))
            .filter(|(post, _)| post.status == PostStatus::Posted)
            .max_by_key(|(post, _)| post.at)
            .map(|(_, clip)| clip.video_id.as_str());
        let waiting = |clip: &Clip| clip.wanted_on(platform) && self.file_of(clip).exists();
        self.state
            .clips
            .iter()
            .enumerate()
            .filter(|(_, clip)| waiting(clip))
            .min_by_key(|(_, clip)| {
                let tries = clip.posts.get(&platform).map_or(0, |post| post.tries);
                (Some(clip.video_id.as_str()) == last_video, tries, clip.made, clip.number)
            })
            .map(|(index, _)| index)
    }

    fn post_one(&mut self, uploader: usize, index: usize) -> Result<bool> {
        let platform = self.uploaders[uploader].platform();
        let clip = self.state.clips[index].clone();
        let tries = clip.posts.get(&platform).map_or(0, |post| post.tries);
        let now = (self.clock)();
        let entry =
            |status, url: String, tries, error: String| Post { status, at: now, url, tries, error };
        // Written down first: if the program is stopped now, the short is not posted twice.
        let marked = entry(PostStatus::Uploading, String::new(), tries, String::new());
        self.state.clips[index].posts.insert(platform, marked);
        self.save()?;

        say(format!("{platform}: posting \"{}\"", clip.title));
        let result = self.uploaders[uploader].post(&self.file_of(&clip), &clip);
        let posts = &mut self.state.clips[index].posts;
        match result {
            Ok(url) => {
                say(format!("{platform}: posted {url}"));
                posts.insert(platform, entry(PostStatus::Posted, url, tries, String::new()));
                self.save()?;
                return Ok(true);
            }
            Err(PostError::Failed(why)) => {
                let tries = tries + 1;
                let status =
                    if tries >= MAX_TRIES { PostStatus::GaveUp } else { PostStatus::Failed };
                posts.insert(platform, entry(status, String::new(), tries, why.clone()));
                self.problem(
                    &format!("{platform} upload"),
                    &format!("{platform} did not take a short: {why}"),
                );
            }
            // The short is not to blame, so this does not count as a try.
            Err(error) => {
                if tries == 0 {
                    posts.remove(&platform);
                } else {
                    let status = PostStatus::Failed;
                    posts.insert(platform, entry(status, String::new(), tries, error.why().into()));
                }
                self.stop_platform(platform, &error);
            }
        }
        self.save()?;
        Ok(false)
    }

    /// Leaves a platform alone for a while.
    fn stop_platform(&mut self, platform: Platform, error: &PostError) {
        let (minutes, text) = match error {
            PostError::Limit { hours, why } => {
                (hours * 60, format!("{platform} wants a break: {why}"))
            }
            PostError::Login(why) => (50, format!("The {platform} login does not work: {why}")),
            PostError::Failed(why) => (20, format!("{platform} could not be reached: {why}")),
        };
        let until = (self.clock)() + Span::minutes(minutes);
        self.state.pause(&platform.to_string(), until, error.why());
        self.problem(&platform.to_string(), &text);
    }

    // ------------------------------------------------------------ finding videos

    fn find_videos(&mut self) -> Result<()> {
        self.take_links();
        self.take_files();
        let now = (self.clock)();
        let every = Span::minutes(self.config.clips.check_channels_minutes - 5);
        if self.state.last_check.is_some_and(|last| now - last < every) {
            return self.save();
        }
        let mut new = 0;
        let mut silent = Vec::new();
        let config = self.config;
        for channel in config.active_channels() {
            match self.studio.videos(&channel.id, false) {
                Ok(found) => new += self.remember(&channel.name, found),
                Err(why) => silent.push(format!("{} ({why})", channel.name)),
            }
        }
        say(format!("Checked {} channels: {new} new videos.", config.active_channels().count()));
        if silent.len() == config.active_channels().count() {
            self.problem("channels", &format!("No channel could be read: {}", silent[0]));
        } else {
            self.state.last_check = Some(now);
            if !silent.is_empty() {
                say(format!("Could not read: {}", silent.join(", ")));
            }
        }
        self.look_further_back();
        self.save()
    }

    /// Some channels rarely upload. When one has nothing left, its older videos are listed.
    fn look_further_back(&mut self) {
        let now = (self.clock)();
        if self.state.paused(DOWNLOADS, now).is_some() {
            return;
        }
        let today = local_day(now, &self.config.posting);
        let config = self.config;
        let empty: Vec<_> = config
            .active_channels()
            .filter(|channel| {
                let has_one = |video: &Video| {
                    video.status == VideoStatus::Waiting && video.channel == channel.name
                };
                !self.state.videos.values().any(has_one)
                    && !self.state.reported.contains_key(&format!("older {}", channel.id))
            })
            .take(2)
            .collect();
        for channel in empty {
            self.state.reported.insert(format!("older {}", channel.id), today);
            match self.studio.videos(&channel.id, true) {
                Ok(found) => {
                    let new = self.remember(&channel.name, found);
                    say(format!("{}: {new} older videos added.", channel.name));
                }
                Err(why) => say(format!("{}: older videos not found ({why})", channel.name)),
            }
        }
    }

    fn remember(&mut self, channel: &str, found: Vec<crate::youtube::Found>) -> usize {
        let clips = &self.config.clips;
        let length = clips.shortest_video_minutes * 60.0..=clips.longest_video_minutes * 60.0;
        let mut new = 0;
        for video in found {
            if video.seconds > 0.0 && !length.contains(&video.seconds) {
                continue;
            }
            self.state.videos.entry(video.id.clone()).or_insert_with(|| {
                new += 1;
                Video {
                    title: video.title,
                    channel: channel.to_string(),
                    url: address(&video.id),
                    published: video.published,
                    seconds: video.seconds,
                    ..empty_video()
                }
            });
        }
        new
    }

    /// Videos the user asked for in links.txt.
    fn take_links(&mut self) {
        let text = fs::read_to_string(self.config.links_file()).unwrap_or_default();
        for id in text.lines().filter_map(id_in) {
            self.state.videos.entry(id.clone()).or_insert_with(|| Video {
                title: address(&id),
                url: address(&id),
                first: true,
                ..empty_video()
            });
        }
    }

    /// The user's own video files in the queue folder.
    fn take_files(&mut self) {
        let Ok(files) = fs::read_dir(self.config.queue_folder()) else { return };
        for path in files.flatten().map(|entry| entry.path()) {
            let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
            let (Some(name), Some(title)) = (path.file_name(), path.file_stem()) else { continue };
            if !path.is_file() || !VIDEO_FILES.contains(&ending.as_str()) {
                continue;
            }
            let title = title.to_string_lossy().into_owned();
            let letters: String =
                title.chars().filter(|c| c.is_ascii_alphanumeric()).take(40).collect();
            let size = path.metadata().map(|data| data.len()).unwrap_or(0);
            self.state.videos.entry(format!("file-{letters}-{size}")).or_insert_with(|| Video {
                title,
                file: Some(PathBuf::from("queue").join(name)),
                first: true,
                ..empty_video()
            });
        }
    }

    // ------------------------------------------------------------ making shorts

    /// How many shorts the platform with the fewest has in hand.
    fn shortest_stock(&self) -> usize {
        self.config.platforms().into_iter().map(|platform| self.stock(platform)).min().unwrap_or(0)
    }

    pub fn stock(&self, platform: Platform) -> usize {
        let ready = |clip: &&Clip| clip.wanted_on(platform) && self.file_of(clip).exists();
        self.state.clips.iter().filter(ready).count()
    }

    fn make_shorts(&mut self, started: Instant) -> Result<()> {
        let wanted = if self.config.practice { 1 } else { self.config.clips.keep_ready };
        while self.shortest_stock() < wanted && started.elapsed() < self.time_for_making {
            let now = (self.clock)();
            let paused = self.state.paused(DOWNLOADS, now).cloned();
            let Some(id) = self.next_video(now, paused.is_some()) else {
                match paused {
                    Some(pause) => {
                        let until = pause.until.with_timezone(&self.config.posting.timezone);
                        say(format!(
                            "No downloads until {} ({})",
                            until.format("%d %b %H:%M"),
                            pause.why
                        ));
                    }
                    None => say("There is no video left to make shorts from."),
                }
                break;
            };
            let video = self.state.videos[&id].clone();
            let result = self.studio.shorts(&id, &video, self.state.clips.len());
            self.note_result(&id, result);
            self.save()?;
        }
        Ok(())
    }

    fn note_result(&mut self, id: &str, result: Result<Vec<Clip>, Trouble>) {
        let now = (self.clock)();
        let video = self.state.videos.get_mut(id).expect("the video was just looked up");
        match result {
            Ok(clips) => {
                say(format!("{} shorts are ready.", clips.len()));
                video.status = VideoStatus::Used;
                video.used = Some(now);
                video.not_before = None;
                video.note.clear();
                if let Some(file) = &video.file {
                    // The user's own file is kept, only out of the way.
                    let done = self.config.queue_folder().join("done");
                    let name = file.file_name().unwrap_or_default();
                    let _ = fs::create_dir_all(&done);
                    let _ = fs::rename(self.config.root.join(file), done.join(name));
                }
                self.state.failures = 0;
                self.state.clips.extend(clips);
            }
            Err(Trouble::Unusable(why)) => {
                say(format!("  Skipped: {why}"));
                video.status = VideoStatus::Skipped;
                video.note = why;
            }
            Err(trouble @ (Trouble::Refused(_) | Trouble::Unclear(_))) => {
                let why = trouble.why().to_string();
                video.not_before = Some(now + Span::hours(12));
                video.note = why.clone();
                if matches!(trouble, Trouble::Unclear(_)) {
                    // Only a video that is unavailable again and again is really gone.
                    video.tries += 1;
                    if video.tries >= MAX_TRIES {
                        video.status = VideoStatus::Skipped;
                    }
                }
                self.state.failures += 1;
                // Asking again and again makes it worse, so the breaks get longer.
                let minutes = [20, 60, 180, 360][self.state.failures.clamp(1, 4) as usize - 1];
                self.state.pause(DOWNLOADS, now + Span::minutes(minutes), &why);
                self.report_failures(&format!("YouTube refuses the downloads: {why}"));
            }
            Err(Trouble::Failed(why)) => {
                video.tries += 1;
                video.not_before = Some(now + Span::hours(6 * i64::from(video.tries)));
                video.note = why.clone();
                if video.tries >= MAX_TRIES {
                    video.status = VideoStatus::Skipped;
                }
                if video.file.is_none() {
                    self.state.pause(DOWNLOADS, now + Span::minutes(20), &why);
                }
                self.state.failures += 1;
                self.report_failures(&format!("Videos cannot be turned into shorts: {why}"));
            }
        }
    }

    /// One video that fails is nothing special. Three in a row are.
    fn report_failures(&mut self, text: &str) {
        if self.state.failures >= 3 {
            self.problem(DOWNLOADS, text);
        } else {
            say(format!("  {text}"));
        }
    }

    /// What the user asked for goes first, then brand-new videos, then the channel that has not
    /// had a turn for the longest time.
    fn next_video(&self, now: DateTime<Utc>, only_files: bool) -> Option<String> {
        let mut last_used: BTreeMap<&str, DateTime<Utc>> = BTreeMap::new();
        for video in self.state.videos.values() {
            if let Some(used) = video.used {
                let last = last_used.entry(video.channel.as_str()).or_insert(used);
                *last = used.max(*last);
            }
        }
        let active: BTreeSet<&str> =
            self.config.active_channels().map(|channel| channel.name.as_str()).collect();
        self.state
            .videos
            .iter()
            .filter(|(_, video)| {
                video.status == VideoStatus::Waiting
                    && video.not_before.is_none_or(|time| time <= now)
                    && (video.file.is_some() || !only_files)
                    && (video.first || active.contains(video.channel.as_str()))
            })
            .min_by_key(|(_, video)| {
                let new = video.published.is_some_and(|time| now - time < Span::days(3));
                let last = last_used.get(video.channel.as_str()).copied();
                (!video.first, !new, last, Reverse(video.published))
            })
            .map(|(id, _)| id.clone())
    }

    // ------------------------------------------------------------ tidying up

    /// Deletes the files of shorts that are out everywhere. A platform that has fallen far behind
    /// loses its oldest shorts, so they do not pile up.
    fn remove_finished(&mut self) {
        if self.config.practice {
            // The shorts of a practice run are there to be looked at.
            return;
        }
        let now = (self.clock)();
        for platform in self.config.platforms() {
            let mut waiting: Vec<usize> = (0..self.state.clips.len())
                .filter(|index| self.state.clips[*index].wanted_on(platform))
                .collect();
            waiting.sort_by_key(|index| Reverse(self.state.clips[*index].made));
            for index in waiting.into_iter().skip(self.config.clips.keep_ready * 2) {
                let post = gave_up(now, "too many shorts were waiting");
                self.state.clips[index].posts.insert(platform, post);
            }
        }
        let platforms = self.config.platforms();
        for clip in self.state.clips.iter().filter(|clip| clip.finished(&platforms)) {
            let _ = fs::remove_file(self.file_of(clip));
        }
        // Files nobody knows about, from a run that was stopped.
        let known: BTreeSet<PathBuf> =
            self.state.clips.iter().map(|clip| self.file_of(clip)).collect();
        for file in fs::read_dir(self.config.clips_folder()).into_iter().flatten().flatten() {
            if !known.contains(&file.path()) {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

fn gave_up(at: DateTime<Utc>, why: &str) -> Post {
    Post { status: PostStatus::GaveUp, at, url: String::new(), tries: 0, error: why.into() }
}

fn empty_video() -> Video {
    Video {
        title: String::new(),
        channel: String::new(),
        url: String::new(),
        published: None,
        seconds: 0.0,
        status: VideoStatus::Waiting,
        first: false,
        file: None,
        tries: 0,
        not_before: None,
        used: None,
        note: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::rc::Rc;

    use chrono::TimeZone;

    use super::*;
    use crate::youtube::Found;

    /// Everything the pretend world outside does and remembers.
    #[derive(Default)]
    struct World {
        now: Cell<DateTime<Utc>>,
        posted: RefCell<Vec<(Platform, String, DateTime<Utc>)>>,
        /// What a platform answers instead of taking the short.
        refuse: RefCell<BTreeMap<Platform, PostError>>,
        /// What YouTube answers instead of giving any video.
        youtube_says: RefCell<Option<Trouble>>,
        /// A video that is gone, although YouTube does not say so clearly.
        gone: RefCell<Option<String>>,
        downloads: Cell<u32>,
        folder: RefCell<PathBuf>,
    }

    struct FakePlatform(Platform, Rc<World>);

    impl Uploader for FakePlatform {
        fn platform(&self) -> Platform {
            self.0
        }
        fn account(&self) -> Result<String, PostError> {
            Ok("me".into())
        }
        fn post(&self, file: &Path, clip: &Clip) -> Result<String, PostError> {
            assert!(file.exists());
            if let Some(error) = self.1.refuse.borrow().get(&self.0) {
                return Err(error.clone());
            }
            self.1.posted.borrow_mut().push((self.0, clip.id.clone(), self.1.now.get()));
            Ok(format!("https://example.com/{}", clip.id))
        }
    }

    struct FakeStudio(Rc<World>);

    impl Studio for FakeStudio {
        /// Every channel uploads one video a day.
        fn videos(&self, channel: &str, older: bool) -> Result<Vec<Found>, String> {
            let day = self.0.now.get().timestamp() / 86_400;
            let days = if older { 15..40 } else { 0..15 };
            Ok(days
                .map(|back| Found {
                    id: format!("{}{}", &channel[18..], day - back),
                    title: "A video".into(),
                    published: Utc.timestamp_opt((day - back) * 86_400, 0).single(),
                    seconds: 0.0,
                })
                .collect())
        }

        fn shorts(&self, id: &str, video: &Video, _turn: usize) -> Result<Vec<Clip>, Trouble> {
            self.0.downloads.set(self.0.downloads.get() + 1);
            if let Some(trouble) = &*self.0.youtube_says.borrow() {
                return Err(trouble.clone());
            }
            if self.0.gone.borrow().as_deref() == Some(id) {
                return Err(Trouble::Unclear("Video unavailable".into()));
            }
            let make = |number: usize| {
                let mut clip = crate::platforms::fake::clip();
                clip.id = format!("{id}-{number}");
                clip.video_id = id.into();
                clip.channel = video.channel.clone();
                clip.number = number;
                clip.made = self.0.now.get();
                fs::write(self.0.folder.borrow().join(format!("{}.mp4", clip.id)), "x").unwrap();
                clip
            };
            Ok((1..=4).map(make).collect())
        }

        fn warning(&self) -> Option<String> {
            None
        }
    }

    struct Test {
        world: Rc<World>,
        config: Config,
        state: State,
        problems: Vec<String>,
    }

    impl Test {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("mp-engine-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let config = Config::parse(&root, include_str!("../channels.toml")).unwrap();
            fs::create_dir_all(config.clips_folder()).unwrap();
            let world = Rc::new(World::default());
            *world.folder.borrow_mut() = config.clips_folder();
            // Midnight in India.
            let start = config.posting.timezone.with_ymd_and_hms(2026, 12, 27, 0, 7, 0).unwrap();
            world.now.set(start.to_utc());
            Self { world, config, state: State::default(), problems: vec![] }
        }

        /// One start of the program, as GitHub does it, and then half an hour passes.
        fn run(&mut self) {
            let world = self.world.clone();
            let platform = |p| Box::new(FakePlatform(p, world.clone())) as Box<dyn Uploader>;
            let clock = self.world.clone();
            let mut engine = Engine {
                config: &self.config,
                state: std::mem::take(&mut self.state),
                uploaders: Platform::ALL.into_iter().map(platform).collect(),
                studio: Box::new(FakeStudio(self.world.clone())),
                clock: Box::new(move || clock.now.get()),
                gap: Duration::ZERO,
                time_for_making: Duration::from_secs(60),
                problems: vec![],
            };
            engine.round().unwrap();
            self.problems.append(&mut engine.problems);
            // What counts is what is in the file, not what was in memory.
            self.state = State::load(&self.config.state_file()).unwrap();
            self.world.now.set(self.world.now.get() + Span::minutes(30));
        }

        fn count(&self, platform: Platform, day: u32) -> usize {
            let day = chrono::NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
            let on_day = |at: &DateTime<Utc>| local_day(*at, &self.config.posting) == day;
            self.world
                .posted
                .borrow()
                .iter()
                .filter(|(p, _, at)| *p == platform && on_day(at))
                .count()
        }

        fn files(&self) -> usize {
            fs::read_dir(self.config.clips_folder()).unwrap().count()
        }
    }

    impl Drop for Test {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.config.root);
        }
    }

    #[test]
    fn at_least_ten_different_shorts_a_day_on_every_platform() {
        let mut test = Test::new("days");
        for _ in 0..4 * 48 {
            test.run();
        }
        for day in 27..=30 {
            for platform in Platform::ALL {
                let wanted = test.config.posting.per_day(platform) as usize;
                assert_eq!(test.count(platform, day), wanted, "{platform} on day {day}");
            }
        }
        let posted = test.world.posted.borrow();
        for platform in Platform::ALL {
            let ids: Vec<&str> =
                posted.iter().filter(|p| p.0 == platform).map(|p| p.1.as_str()).collect();
            let different: BTreeSet<&&str> = ids.iter().collect();
            assert_eq!(ids.len(), different.len(), "{platform} got a short twice");
            // Two shorts of the same video do not follow each other.
            let video = |id: &str| id.rsplit_once('-').unwrap().0.to_string();
            let twins = ids.windows(2).filter(|pair| video(pair[0]) == video(pair[1])).count();
            assert!(twins * 10 <= ids.len(), "{twins} twins on {platform}");
        }
        assert!(test.problems.is_empty(), "{:?}", test.problems);
        assert!(test.files() <= 2 * test.config.clips.keep_ready + 4, "{}", test.files());
        let channels: BTreeSet<&str> = test
            .state
            .videos
            .values()
            .filter(|v| v.used.is_some())
            .map(|v| v.channel.as_str())
            .collect();
        assert!(channels.len() >= 10, "only {channels:?}");
    }

    #[test]
    fn a_day_without_youtube_is_bridged_and_youtube_is_left_in_peace() {
        youtube_refuses_for_a_day("refused", Trouble::Refused("not a bot".into()));
    }

    #[test]
    fn a_refusal_that_looks_like_missing_videos_costs_no_video() {
        youtube_refuses_for_a_day("unclear", Trouble::Unclear("Video unavailable".into()));
    }

    fn youtube_refuses_for_a_day(name: &str, answer: Trouble) {
        let mut test = Test::new(name);
        for _ in 0..48 {
            test.run();
        }
        let before = test.world.downloads.get();
        test.world.youtube_says.replace(Some(answer));
        for _ in 0..48 {
            test.run();
        }
        let tries = test.world.downloads.get() - before;
        assert!((3..=8).contains(&tries), "{tries} tries");
        assert!(test.count(Platform::YouTube, 28) >= 10);
        assert!(test.count(Platform::Instagram, 28) >= 10);
        assert_eq!(test.problems.iter().filter(|p| p.contains("refuses")).count(), 1);
        let lost = test.state.videos.values().filter(|v| v.status == VideoStatus::Skipped).count();
        assert_eq!(lost, 0);

        test.world.youtube_says.replace(None);
        for _ in 0..2 * 48 {
            test.run();
        }
        assert_eq!(test.count(Platform::Instagram, 30), 12);
    }

    #[test]
    fn a_video_that_stays_unavailable_is_given_up_and_the_others_go_on() {
        let mut test = Test::new("gone");
        test.run();
        let waiting = |(_, video): &(&String, &Video)| video.status == VideoStatus::Waiting;
        let gone = test.state.videos.iter().find(waiting).unwrap().0.clone();
        test.state.videos.get_mut(&gone).unwrap().first = true;
        test.world.gone.replace(Some(gone.clone()));
        for _ in 0..4 * 48 {
            test.run();
        }
        assert_eq!(test.state.videos[&gone].status, VideoStatus::Skipped);
        assert_eq!(test.state.videos[&gone].tries, MAX_TRIES);
        assert!(test.count(Platform::YouTube, 29) >= 10);
        assert!(!test.problems.iter().any(|p| p.contains("refuses")), "{:?}", test.problems);
    }

    #[test]
    fn one_platform_in_trouble_does_not_stop_the_others() {
        let mut test = Test::new("trouble");
        let expired = PostError::Login("the key has expired".into());
        test.world.refuse.borrow_mut().insert(Platform::Instagram, expired);
        for _ in 0..3 * 48 {
            test.run();
        }
        assert_eq!(test.count(Platform::Instagram, 29), 0);
        assert_eq!(test.count(Platform::YouTube, 29), 10);
        assert_eq!(test.count(Platform::Facebook, 29), 12);
        assert!(test.files() <= 3 * test.config.clips.keep_ready, "{}", test.files());
        let logins = test.problems.iter().filter(|p| p.contains("login")).count();
        assert_eq!(logins, 3, "once a day: {:?}", test.problems);
        assert!(test.problems.iter().any(|p| p.contains("yesterday: Instagram 0")));

        test.world.refuse.borrow_mut().clear();
        for _ in 0..48 {
            test.run();
        }
        assert_eq!(test.count(Platform::Instagram, 30), 12);
    }

    #[test]
    fn an_interrupted_upload_is_never_posted_again() {
        let mut test = Test::new("interrupted");
        for _ in 0..16 {
            test.run();
        }
        let clip = test.state.clips.iter_mut().find(|clip| clip.posts.is_empty()).unwrap();
        let id = clip.id.clone();
        let post = Post { status: PostStatus::Uploading, ..gave_up(Utc::now(), "") };
        clip.posts.insert(Platform::YouTube, post);
        for _ in 0..48 {
            test.run();
        }
        let posted = test.world.posted.borrow();
        assert!(!posted.iter().any(|p| p.0 == Platform::YouTube && p.1 == id));
        assert!(posted.iter().any(|p| p.0 == Platform::Facebook && p.1 == id));
    }

    #[test]
    fn lost_files_are_made_again() {
        let mut test = Test::new("lost");
        test.run();
        assert_eq!(test.files(), 12);
        fs::remove_dir_all(test.config.clips_folder()).unwrap();
        fs::create_dir_all(test.config.clips_folder()).unwrap();
        for _ in 0..47 {
            test.run();
        }
        assert_eq!(test.count(Platform::Facebook, 27), 12);
    }

    #[test]
    fn links_and_files_from_the_user_go_first() {
        let mut test = Test::new("links");
        let link = "# note\nhttps://youtu.be/ADeL0lP2X1Q\nhttps://youtu.be/ADeL0lP2X1Q\n";
        fs::write(test.config.links_file(), link).unwrap();
        fs::create_dir_all(test.config.queue_folder()).unwrap();
        fs::write(test.config.queue_folder().join("My trip.mp4"), "film").unwrap();
        test.run();
        let first: BTreeSet<&str> =
            test.state.clips[..8].iter().map(|clip| clip.video_id.as_str()).collect();
        assert_eq!(first, BTreeSet::from(["ADeL0lP2X1Q", "file-Mytrip-4"]));
        assert!(test.config.queue_folder().join("done").join("My trip.mp4").exists());
        assert_eq!(fs::read_to_string(test.config.links_file()).unwrap(), link);
    }
}
