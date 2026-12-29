//! One round of work: post what is due, look for new videos, and make new shorts.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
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

impl<'a> Engine<'a> {
    pub fn round(&mut self) -> Result<()> {
        let started = Instant::now();
        let now = (self.clock)();
        self.state.started.get_or_insert(now);
        self.look_after_old_posts();
        self.look_after_lost_files();
        self.drop_removed_channels();
        self.check_yesterday();

        // Posting comes first; making new shorts can take a while.
        let mut missing = self.due_now();
        self.post(&mut missing)?;
        self.find_videos()?;
        self.notice_new_login();
        self.make_shorts(started)?;
        // Now there may be shorts for what could not be posted before.
        self.post(&mut missing)?;

        if missing.values().any(|count| *count > 0) && self.least_stock() == 0 {
            self.problem("stock", "There are no finished shorts left to post.");
        }
        // The computer of the user looks at this and sends a new login (see `cookies.rs`).
        self.state.login_is_old |= self.studio.warning().is_some();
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

    /// The names of the channels that are switched on. They live as long as the settings do.
    fn active_names(&self) -> BTreeSet<&'a str> {
        let config = self.config;
        config.active_channels().map(|channel| channel.name.as_str()).collect()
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

    /// Shorts that were finished before their channel was taken out of the settings are not posted
    /// any more. What the user asked for by hand is.
    fn drop_removed_channels(&mut self) {
        let now = (self.clock)();
        let active = self.active_names();
        for clip in &mut self.state.clips {
            let video = self.state.videos.get(&clip.video_id);
            if !video.is_some_and(|v| !v.first && !active.contains(v.channel.as_str())) {
                continue;
            }
            for platform in self.config.platforms() {
                if clip.wanted_on(platform) {
                    clip.posts.insert(platform, gave_up(now, "its channel was removed"));
                }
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
                let posted = self.state.posted_at(platform, today, posting.timezone);
                let due = if self.config.practice {
                    1
                } else {
                    to_post_now(now, &posted, platform, posting)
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

    /// The channels take turns: the next short is from the one that has waited longest on this
    /// platform. What the user asked for goes first.
    fn next_clip(&self, platform: Platform) -> Option<usize> {
        let clips = &self.state.clips;
        let mut last: BTreeMap<&str, DateTime<Utc>> = BTreeMap::new();
        for clip in clips {
            if let Some(post) = clip.posts.get(&platform)
                && post.status == PostStatus::Posted
            {
                let at = last.entry(self.whose_turn(clip)).or_insert(post.at);
                *at = post.at.max(*at);
            }
        }
        (0..clips.len())
            .filter(|index| {
                clips[*index].wanted_on(platform) && self.file_of(&clips[*index]).exists()
            })
            .min_by_key(|index| {
                let clip = &clips[*index];
                let video = self.state.videos.get(&clip.video_id);
                let tries = clip.posts.get(&platform).map_or(0, |post| post.tries);
                (
                    !video.is_some_and(|video| video.first),
                    tries,
                    last.get(self.whose_turn(clip)).copied(),
                    Reverse(video.and_then(|video| video.published)),
                    clip.video_id.as_str(),
                    clip.number,
                )
            })
    }

    /// The channel of a short. Every video the user asked for has a turn of its own.
    fn whose_turn<'b>(&'b self, clip: &'b Clip) -> &'b str {
        match self.state.videos.get(&clip.video_id) {
            Some(video) if !video.first && !video.channel.is_empty() => &video.channel,
            _ => &clip.video_id,
        }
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
                let link = url.clone();
                posts.insert(platform, entry(PostStatus::Posted, url, tries, String::new()));
                self.save()?;
                let image = self.file_of(&clip).with_extension("jpg");
                if image.exists()
                    && let Err(error) = self.uploaders[uploader].thumbnail(&link, &image)
                {
                    // The short is out, so this is nothing to try again for.
                    say(format!("  {platform} did not take the thumbnail: {}", error.why()));
                }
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
            match self.studio.videos(&channel.id) {
                Ok(found) => new += self.remember(&channel.name, found),
                Err(why) => silent.push(format!("{} ({why})", channel.name)),
            }
        }
        let all = config.active_channels().count();
        say(format!("Read {} of {all} channels: {new} new videos.", all - silent.len()));
        if silent.is_empty() {
            self.state.last_check = Some(now);
        } else {
            // Without the time of this check they are asked again in the next run.
            say(format!("Could not read, will try again: {}", silent.join(", ")));
        }
        if silent.len() == all {
            self.problem("channels", &format!("No channel could be read: {}", silent[0]));
        }
        self.forget_old_videos();
        self.save()
    }

    /// The latest video of every channel. One that can never be used (too long, only for members…)
    /// does not count.
    fn latest_videos(&self) -> BTreeSet<String> {
        let active = self.active_names();
        let mut latest: BTreeMap<&str, (Option<DateTime<Utc>>, &String)> = BTreeMap::new();
        for (id, video) in &self.state.videos {
            if video.status == VideoStatus::Skipped || !active.contains(video.channel.as_str()) {
                continue;
            }
            let this = (video.published, id);
            let best = latest.entry(video.channel.as_str()).or_insert(this);
            *best = this.max(*best);
        }
        latest.into_values().map(|(_, id)| id.clone()).collect()
    }

    /// Only the latest video of each channel is wanted. An older one that nobody used is dropped.
    fn forget_old_videos(&mut self) {
        let latest = self.latest_videos();
        self.state.videos.retain(|id, video| {
            video.status != VideoStatus::Waiting || video.first || latest.contains(id)
        });
    }

    /// Notes the latest video of a channel, no matter how old it is. When that one was used
    /// already, the channel waits until it uploads something new: no video is used twice.
    fn remember(&mut self, channel: &str, mut found: Vec<crate::youtube::Found>) -> usize {
        found.sort_by_key(|video| Reverse(video.published));
        for video in found {
            if let Some(known) = self.state.videos.get_mut(&video.id) {
                // The old version of the bot did not write down whose video it was.
                known.channel = channel.to_string();
                known.published = known.published.or(video.published);
                if known.status == VideoStatus::Skipped {
                    continue;
                }
                return 0;
            }
            let new = Video {
                title: video.title,
                channel: channel.to_string(),
                url: address(&video.id),
                published: video.published,
                ..empty_video()
            };
            self.state.videos.insert(video.id, new);
            return 1;
        }
        0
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

    /// With a new YouTube login the downloads are tried again at once, not after the break that the
    /// old one had led to.
    fn notice_new_login(&mut self) {
        let login = self.config.keys.youtube_cookies.trim();
        let mut mark = DefaultHasher::new();
        login.hash(&mut mark);
        let mark = if login.is_empty() { String::new() } else { format!("{:016x}", mark.finish()) };
        if mark == self.state.login {
            return;
        }
        self.state.login = mark;
        self.state.login_is_old = false;
        if login.is_empty() || self.state.failures == 0 {
            return;
        }
        say("There is a new YouTube login. The downloads are tried again.");
        self.state.failures = 0;
        self.state.pauses.remove(DOWNLOADS);
        self.state.reported.remove("login");
        self.state.reported.remove(DOWNLOADS);
        for video in self.state.videos.values_mut() {
            if video.status == VideoStatus::Waiting {
                video.not_before = None;
            }
        }
    }

    /// How many shorts the platform with the fewest has in hand.
    fn least_stock(&self) -> usize {
        let platforms = self.config.platforms();
        platforms.into_iter().map(|platform| self.stock(platform)).min().unwrap_or(0)
    }

    fn ready(&self, platform: Platform) -> impl Iterator<Item = &Clip> {
        let clips = self.state.clips.iter();
        clips.filter(move |clip| clip.wanted_on(platform) && self.file_of(clip).exists())
    }

    pub fn stock(&self, platform: Platform) -> usize {
        self.ready(platform).count()
    }

    /// Makes shorts from the latest video of every channel that has one nobody used yet. They are
    /// kept until it is their turn, so days on which YouTube refuses the downloads do not stop the
    /// posting.
    fn make_shorts(&mut self, started: Instant) -> Result<()> {
        let enough = |engine: &Self| engine.config.practice && engine.least_stock() > 0;
        while !enough(self) && started.elapsed() < self.time_for_making {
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
                    None => say("No channel has a new video to make shorts from."),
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

    /// What the user asked for goes first. Then the channels take turns with their latest videos,
    /// beginning with the one that has waited longest.
    fn next_video(&self, now: DateTime<Utc>, only_files: bool) -> Option<String> {
        let mut last_used: BTreeMap<&str, DateTime<Utc>> = BTreeMap::new();
        for video in self.state.videos.values() {
            if let Some(used) = video.used {
                let last = last_used.entry(video.channel.as_str()).or_insert(used);
                *last = used.max(*last);
            }
        }
        let latest = self.latest_videos();
        self.state
            .videos
            .iter()
            .filter(|(id, video)| {
                video.status == VideoStatus::Waiting
                    && video.not_before.is_none_or(|time| time <= now)
                    && (video.file.is_some() || !only_files)
                    && (video.first || latest.contains(*id))
            })
            .min_by_key(|(_, video)| {
                let last = last_used.get(video.channel.as_str()).copied();
                (!video.first, last, Reverse(video.published))
            })
            .map(|(id, _)| id.clone())
    }

    // ------------------------------------------------------------ tidying up

    /// Gives up shorts of a video when there are shorts of a later one of the same channel, and
    /// deletes the files of those that are not needed any more.
    fn remove_finished(&mut self) {
        if self.config.practice {
            // The shorts of a practice run are there to be looked at.
            return;
        }
        let now = (self.clock)();
        let mut latest: BTreeMap<&str, DateTime<Utc>> = BTreeMap::new();
        let videos = &self.state.videos;
        for video in self.state.clips.iter().filter_map(|clip| videos.get(&clip.video_id)) {
            if let Some(published) = video.published {
                let last = latest.entry(video.channel.as_str()).or_insert(published);
                *last = published.max(*last);
            }
        }
        for clip in &mut self.state.clips {
            let Some(video) = videos.get(&clip.video_id).filter(|video| !video.first) else {
                continue;
            };
            if video.published >= latest.get(video.channel.as_str()).copied() {
                continue;
            }
            for platform in self.config.platforms() {
                if clip.wanted_on(platform) {
                    clip.posts.insert(platform, gave_up(now, "the channel has a newer video"));
                }
            }
        }
        let platforms = self.config.platforms();
        for clip in self.state.clips.iter().filter(|clip| clip.finished(&platforms)) {
            let _ = fs::remove_file(self.file_of(clip));
            let _ = fs::remove_file(self.file_of(clip).with_extension("jpg"));
        }
        // Files nobody knows about, from a run that was stopped.
        let known: BTreeSet<PathBuf> =
            self.state.clips.iter().map(|clip| self.file_of(clip)).collect();
        for file in fs::read_dir(self.config.clips_folder()).into_iter().flatten().flatten() {
            if !known.contains(&file.path().with_extension("mp4")) {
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
        /// The channels that cannot be read.
        silent: RefCell<BTreeSet<String>>,
        /// The days between two uploads of a channel, when it is not one.
        rest: Cell<i64>,
        /// The shorts that got a thumbnail after they were posted.
        thumbnails: RefCell<Vec<(Platform, String)>>,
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
        fn thumbnail(&self, link: &str, image: &Path) -> Result<(), PostError> {
            assert!(image.exists());
            self.1.thumbnails.borrow_mut().push((self.0, link.into()));
            Err(PostError::Failed("no thumbnails today".into()))
        }
    }

    struct FakeStudio(Rc<World>);

    impl Studio for FakeStudio {
        /// Every channel uploads one video a day, or fewer.
        fn videos(&self, channel: &str) -> Result<Vec<Found>, String> {
            if self.0.silent.borrow().contains(channel) {
                return Err("YouTube answered 503".into());
            }
            let every = 86_400 * self.0.rest.get().max(1);
            let last = self.0.now.get().timestamp() / every;
            Ok((0..15)
                .map(|back| Found {
                    id: format!("{}{}", &channel[18..], last - back),
                    title: "A video".into(),
                    published: Utc.timestamp_opt((last - back) * every, 0).single(),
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

        /// The channels that got a short on a platform, in the order of posting.
        fn channels(&self, platform: Platform) -> Vec<String> {
            let posted = self.world.posted.borrow();
            let ids = posted.iter().filter(|p| p.0 == platform).map(|p| p.1.rsplit_once('-'));
            ids.map(|id| self.state.videos[id.unwrap().0].channel.clone()).collect()
        }

        /// The shorts of one video of every channel.
        fn all(&self) -> usize {
            4 * self.config.active_channels().count()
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
            // All channels had their turn before the first one gets another.
            let channels = test.channels(platform);
            let all = test.config.active_channels().count();
            for turn in channels.chunks_exact(all) {
                assert_eq!(turn.iter().collect::<BTreeSet<_>>().len(), all, "{turn:?}");
            }
        }
        assert!(test.problems.is_empty(), "{:?}", test.problems);
        assert!(test.files() <= test.all(), "{}", test.files());
    }

    #[test]
    fn every_short_is_from_the_latest_video_of_its_channel() {
        let mut test = Test::new("latest");
        for _ in 0..4 * 48 {
            test.run();
        }
        for (platform, id, at) in test.world.posted.borrow().iter() {
            let video = &test.state.videos[id.rsplit_once('-').unwrap().0];
            // The next video comes after 24 hours, and is found at most an hour later.
            let hours = (*at - video.published.unwrap()).num_hours();
            assert!(hours <= 25, "{platform} got a video that was {hours} h old");
        }
        // One video for each channel and day; the first day begins with the one of the day before.
        assert_eq!(test.world.downloads.get() as usize, 5 * test.all() / 4);
    }

    #[test]
    fn an_old_latest_video_is_used_too_but_never_twice() {
        let mut test = Test::new("once");
        test.world.rest.set(400);
        for _ in 0..12 * 48 {
            test.run();
        }
        let channels = test.config.active_channels().count();
        assert_eq!(test.world.downloads.get() as usize, channels);
        for platform in Platform::ALL {
            let posted = test.world.posted.borrow();
            let ids: Vec<&String> =
                posted.iter().filter(|p| p.0 == platform).map(|p| &p.1).collect();
            assert_eq!(ids.len(), test.all(), "{platform}");
            assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len(), "{platform}");
            let first: BTreeSet<String> =
                test.channels(platform).into_iter().take(channels).collect();
            assert_eq!(first.len(), channels, "{platform} left out a channel");
        }
        assert_eq!(test.files(), 0);
        assert!(test.problems.iter().any(|p| p.contains("no finished shorts left")));

        // A new video sets the channel going again.
        test.world.rest.set(1);
        let before = test.world.posted.borrow().len();
        for _ in 0..48 {
            test.run();
        }
        assert!(test.world.posted.borrow().len() > before + 30);
    }

    #[test]
    fn a_channel_that_was_silent_is_asked_again_in_the_next_run() {
        let mut test = Test::new("silent");
        let silent = test.config.channels[0].clone();
        test.world.silent.borrow_mut().insert(silent.id.clone());
        test.run();
        let known = |test: &Test| test.state.videos.values().any(|v| v.channel == silent.name);
        assert!(!known(&test));
        assert_eq!(test.files(), test.all() - 4);
        assert!(test.problems.is_empty(), "{:?}", test.problems);
        test.world.silent.borrow_mut().clear();
        test.run();
        assert!(known(&test));
        assert_eq!(test.files(), test.all());
    }

    #[test]
    fn a_latest_video_that_cannot_be_used_makes_room_for_the_one_before() {
        let mut test = Test::new("unusable");
        test.world.rest.set(400);
        test.run();
        let name = test.config.channels[0].name.clone();
        let of_channel = |v: &Video| v.channel == name;
        let latest = test.state.videos.iter().find(|(_, v)| of_channel(v)).unwrap().0.clone();
        test.state.clips.retain(|clip| clip.video_id != latest);
        test.state.videos.get_mut(&latest).unwrap().status = VideoStatus::Skipped;
        for _ in 0..3 {
            test.run();
        }
        let used: Vec<&String> = test
            .state
            .videos
            .iter()
            .filter(|(_, v)| of_channel(v) && v.status == VideoStatus::Used)
            .map(|(id, _)| id)
            .collect();
        assert_eq!(used.len(), 1);
        assert_ne!(*used[0], latest);
    }

    #[test]
    fn videos_of_the_old_version_are_not_used_again() {
        let mut test = Test::new("old");
        test.world.rest.set(400);
        let channel = test.config.channels[0].clone();
        let studio = FakeStudio(test.world.clone());
        let latest = studio.videos(&channel.id).unwrap()[0].id.clone();
        // It wrote down neither the channel nor the time.
        let used = Video { status: VideoStatus::Used, ..empty_video() };
        test.state.videos.insert(latest.clone(), used);
        for _ in 0..48 {
            test.run();
        }
        assert_eq!(test.state.videos[&latest].channel, channel.name);
        assert!(!test.channels(Platform::Facebook).contains(&channel.name));
        assert!(!test.state.clips.iter().any(|clip| clip.video_id == latest));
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
    fn thumbnails_stay_until_their_short_is_out_and_never_stop_one() {
        let mut test = Test::new("thumbnails");
        test.run();
        let images = |test: &Test| -> Vec<PathBuf> {
            fs::read_dir(test.config.clips_folder())
                .unwrap()
                .map(|file| file.unwrap().path())
                .filter(|file| file.extension().is_some_and(|ending| ending == "jpg"))
                .collect()
        };
        for _ in 0..2 * 48 {
            for clip in &test.state.clips {
                let video = test.config.clips_folder().join(format!("{}.mp4", clip.id));
                if video.exists() {
                    fs::write(video.with_extension("jpg"), "x").unwrap();
                }
            }
            test.run();
        }
        assert!(!images(&test).is_empty());
        let given = test.world.thumbnails.borrow().clone();
        assert!(given.len() > 2 * 20, "{}", given.len());
        let posted = test.world.posted.borrow().clone();
        assert!(given.iter().all(|(platform, link)| {
            posted.iter().any(|(where_, id, _)| where_ == platform && link.ends_with(id.as_str()))
        }));
        for image in images(&test) {
            assert!(image.with_extension("mp4").exists(), "{} was left behind", image.display());
        }
        assert!(test.problems.is_empty(), "{:?}", test.problems);
    }

    #[test]
    fn a_new_login_ends_the_break_at_once() {
        let mut test = Test::new("login");
        test.config.keys.youtube_cookies = "old".into();
        test.world.youtube_says.replace(Some(Trouble::Refused("not a bot".into())));
        for _ in 0..12 {
            test.run();
        }
        let now = test.world.now.get();
        assert!(test.state.paused(DOWNLOADS, now).is_some());
        let before = test.world.downloads.get();

        // The same login again changes nothing.
        test.run();
        assert_eq!(test.world.downloads.get(), before);

        test.config.keys.youtube_cookies = "new".into();
        test.world.youtube_says.replace(None);
        test.run();
        assert!(test.world.downloads.get() > before);
        assert!(test.files() >= 8);
        assert!(!fs::read_to_string(test.config.state_file()).unwrap().contains("\"new\""));
    }

    #[test]
    fn a_video_that_stays_unavailable_is_given_up_and_the_others_go_on() {
        let mut test = Test::new("gone");
        let gone = "ADeL0lP2X1Q".to_string();
        fs::write(test.config.links_file(), format!("https://youtu.be/{gone}")).unwrap();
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
        assert!(test.files() <= test.all(), "{}", test.files());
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
        // One that is soon to be posted.
        let clips = test.state.clips.iter_mut().filter(|clip| clip.posts.is_empty());
        let clip = clips.min_by_key(|clip| (clip.number, clip.video_id.clone())).unwrap();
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
        assert_eq!(test.files(), test.all());
        fs::remove_dir_all(test.config.clips_folder()).unwrap();
        fs::create_dir_all(test.config.clips_folder()).unwrap();
        for _ in 0..47 {
            test.run();
        }
        assert_eq!(test.count(Platform::Facebook, 27), 12);
    }

    #[test]
    fn nothing_more_is_posted_from_a_channel_that_was_removed() {
        let mut test = Test::new("removed");
        for _ in 0..20 {
            test.run();
        }
        // They have shorts that are finished, but not out yet.
        let platforms = test.config.platforms();
        let removed: BTreeSet<String> =
            test.config.channels.drain(..5).map(|channel| channel.name).collect();
        let waiting = |c: &Clip| removed.contains(&c.channel) && !c.finished(&platforms);
        assert!(test.state.clips.iter().filter(|clip| waiting(clip)).count() >= 10);
        let before = test.world.posted.borrow().len();
        for _ in 0..2 * 48 {
            test.run();
        }
        let posted = test.world.posted.borrow();
        assert!(posted.len() > before + 20);
        for (platform, id, _) in &posted[before..] {
            let video = &test.state.videos[id.rsplit_once('-').unwrap().0];
            assert!(!removed.contains(&video.channel), "{platform} still got {id}");
        }
        let left = |v: &Video| removed.contains(&v.channel) && v.status == VideoStatus::Waiting;
        assert!(!test.state.videos.values().any(left));
        let mut clips = test.state.clips.iter();
        assert!(clips.all(|c| !removed.contains(&c.channel) || c.finished(&platforms)));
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
