//! The heavy work: from a YouTube video to finished shorts.

use std::fs;
use std::path::Path;

use chrono::Utc;

use crate::ai::Brain;
use crate::captions::Transcript;
use crate::config::{Config, Thumbnail};
use crate::media::{self, Cut};
use crate::moments::Signals;
use crate::state::{Clip, Video};
use crate::subtitles::subtitles;
use crate::text::{self, Source};
use crate::thumbnail;
use crate::tools::say;
use crate::youtube::{self, Found, Trouble, YtDlp};

pub trait Studio {
    /// The long videos of a channel: the newest ones, or far back.
    fn videos(&self, channel: &str) -> Result<Vec<Found>, String>;
    /// Makes the shorts of one video and puts their files into the clips folder.
    fn shorts(&self, id: &str, video: &Video, turn: usize) -> Result<Vec<Clip>, Trouble>;
    /// Something the user should know about, although the work went on.
    fn warning(&self) -> Option<String>;
}

pub struct RealStudio<'a> {
    config: &'a Config,
    brain: Brain,
    yt_dlp: YtDlp<'a>,
    hashtags: Vec<String>,
}

impl<'a> RealStudio<'a> {
    pub fn new(config: &'a Config) -> Self {
        let list = fs::read_to_string(config.root.join("instagram_hashtags.txt"));
        Self {
            config,
            brain: Brain::new(config),
            yt_dlp: YtDlp::new(config),
            hashtags: text::read_hashtags(&list.unwrap_or_default()),
        }
    }

    /// What is said in the video. A short without subtitles is not wanted, so when nobody can
    /// write them, the video has to wait. (When nothing is said, there is nothing to write.)
    fn listen(
        &self,
        id: &str,
        video: &Video,
        file: &Path,
        seconds: f64,
        job: &Path,
    ) -> Result<Transcript, Trouble> {
        let sound = job.join("sound.mp3");
        let why = match media::sound(&self.config.tools, file, seconds, &sound)
            .map_err(|error| format!("{error:#}"))
            .and_then(|()| self.brain.listen(&sound))
        {
            Ok(transcript) => return Ok(transcript),
            Err(why) => why,
        };
        if video.file.is_some() {
            return Err(Trouble::Failed(format!("no subtitles could be made: {why}")));
        }
        say(format!("  {why}. Taking YouTube's own subtitles instead."));
        self.yt_dlp.subtitles(id, job).map_err(|trouble| {
            Trouble::Failed(format!("no subtitles could be made: {why}; {}", trouble.why()))
        })
    }

    fn work(&self, id: &str, video: &Video, turn: usize, job: &Path) -> Result<Vec<Clip>, Trouble> {
        let failed = |error: anyhow::Error| Trouble::Failed(format!("{error:#}"));
        let (file, title, channel, heatmap) = match &video.file {
            Some(file) => (
                self.config.root.join(file),
                video.title.clone(),
                video.channel.clone(),
                Vec::new(),
            ),
            None => {
                say(format!("Downloading: {}", video.title));
                let got = self.yt_dlp.download(id, job)?;
                (got.file, got.title, got.channel, got.heatmap)
            }
        };
        let source = Source { title: &title, channel: &channel, url: &video.url };
        let total = media::seconds(&self.config.tools, &file).map_err(failed)?;

        say(format!("Listening to {:.0} minutes: {title}", total / 60.0));
        let transcript = self.listen(id, video, &file, total, job)?;
        // Without the sound only the words count.
        let decibels = media::loudness(&self.config.tools, &file).unwrap_or_default();
        let signals = Signals::new(&decibels, &heatmap);
        let wanted = &self.config.clips;
        let moments = self.brain.choose(
            &transcript,
            &source,
            &signals,
            total,
            wanted.per_video,
            wanted.seconds,
        );

        let folder = self.config.clips_folder();
        fs::create_dir_all(&folder).map_err(|error| failed(error.into()))?;
        say(format!("Making {} shorts: {title}", moments.len()));
        let mut cuts = Vec::new();
        for (index, moment) in moments.iter().enumerate() {
            let number = index + 1;
            let lines =
                subtitles(&transcript.words, moment.start, moment.seconds, &self.config.look);
            let name = format!("{number}.ass");
            fs::write(job.join(&name), &lines).map_err(|error| failed(error.into()))?;
            cuts.push(Cut {
                folder: job,
                source: &file,
                start: moment.start,
                seconds: moment.seconds,
                subtitles: (!lines.is_empty()).then_some(name),
                out: folder.join(format!("{id}-{number}.mp4")),
            });
        }
        media::render_all(&self.config.tools, &self.config.look, &cuts).map_err(failed)?;

        if self.config.look.thumbnail != Thumbnail::Off {
            for (cut, moment) in cuts.iter().zip(&moments) {
                let choose = |shown: &[u8]| self.brain.cover(shown, &transcript, &source, *moment);
                let look = self.config.look.thumbnail;
                if let Err(error) = thumbnail::make(&self.config.tools, look, cut, choose) {
                    say(format!("  No thumbnail for {}: {error:#}", cut.out.display()));
                }
            }
        }

        let mut clips = Vec::new();
        for (index, moment) in moments.iter().enumerate() {
            let number = index + 1;
            let words = self.brain.write(&transcript, &source, *moment, number);
            let tags = text::hashtags(&words.hashtags, &self.hashtags, turn + index);
            clips.push(Clip {
                id: format!("{id}-{number}"),
                video_id: id.to_string(),
                channel: channel.clone(),
                number,
                seconds: moment.seconds,
                title: text::youtube_title(&words.title),
                youtube_description: text::youtube_description(&words, &source),
                instagram_caption: text::instagram_caption(&words, &source, &tags),
                facebook_caption: text::facebook_caption(&words, &source, &tags),
                made: Utc::now(),
                posts: Default::default(),
            });
        }
        if self.config.practice {
            for clip in &clips {
                let instagram =
                    text::with_tag(&clip.instagram_caption, &self.config.accounts.instagram_tag);
                say(format!(
                    "--- {}\nTITLE\n{}\nYOUTUBE\n{}\nINSTAGRAM\n{instagram}\nFACEBOOK\n{}",
                    clip.id, clip.title, clip.youtube_description, clip.facebook_caption
                ));
            }
        }
        Ok(clips)
    }
}

impl Studio for RealStudio<'_> {
    fn videos(&self, channel: &str) -> Result<Vec<Found>, String> {
        youtube::newest(channel)
    }

    fn shorts(&self, id: &str, video: &Video, turn: usize) -> Result<Vec<Clip>, Trouble> {
        let job = self.config.work().join("job");
        let _ = fs::remove_dir_all(&job);
        fs::create_dir_all(&job).map_err(|error| Trouble::Failed(error.to_string()))?;
        let result = self.work(id, video, turn, &job);
        // The big download is not needed any more.
        let _ = fs::remove_dir_all(&job);
        result
    }

    fn warning(&self) -> Option<String> {
        self.yt_dlp.login_is_old().then(|| {
            "YouTube has ended the login (YTDLP_COOKIES), and may refuse the downloads now. Your \
             computer sends a new one when it is on. If it does not, sign in again with: \
             money-printer cookies setup"
                .to_string()
        })
    }
}
