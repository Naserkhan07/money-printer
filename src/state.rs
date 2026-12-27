//! Everything the bot has to remember between two runs, in one readable file.
//! It holds no secrets, so the GitHub workflow can commit it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::config::Platform;

/// After this many failures a short is given up on that platform.
pub const MAX_TRIES: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoStatus {
    Waiting,
    Used,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Video {
    pub title: String,
    pub channel: String,
    pub url: String,
    #[serde(default)]
    pub published: Option<DateTime<Utc>>,
    /// 0 when it is not known yet.
    #[serde(default)]
    pub seconds: f64,
    pub status: VideoStatus,
    /// Asked for by hand (links.txt or the queue folder), so it goes first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tries: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PostStatus {
    /// Written down before an upload starts. Finding it later means the program was stopped
    /// in the middle, so nobody knows whether the short went out.
    Uploading,
    Posted,
    Failed,
    GaveUp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Post {
    pub status: PostStatus,
    pub at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tries: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Clip {
    /// Also the name of its video file in work/clips.
    pub id: String,
    pub video_id: String,
    pub channel: String,
    pub number: usize,
    pub seconds: f64,
    pub title: String,
    pub youtube_description: String,
    pub instagram_caption: String,
    pub facebook_caption: String,
    pub made: DateTime<Utc>,
    #[serde(default)]
    pub posts: BTreeMap<Platform, Post>,
}

impl Clip {
    /// True while this platform should still get the short.
    pub fn wanted_on(&self, platform: Platform) -> bool {
        match self.posts.get(&platform) {
            None => true,
            Some(post) => post.status == PostStatus::Failed && post.tries < MAX_TRIES,
        }
    }

    pub fn finished(&self, platforms: &[Platform]) -> bool {
        platforms.iter().all(|platform| !self.wanted_on(*platform))
    }

    pub fn posted(&self) -> impl Iterator<Item = (Platform, &Post)> {
        self.posts
            .iter()
            .filter(|(_, post)| post.status == PostStatus::Posted)
            .map(|(platform, post)| (*platform, post))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pause {
    pub until: DateTime<Utc>,
    pub why: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    /// When the bot first ran.
    #[serde(default)]
    pub started: Option<DateTime<Utc>>,
    /// When the channels were last checked for new videos.
    #[serde(default)]
    pub last_check: Option<DateTime<Utc>>,
    /// A short mark of the saved YouTube login, to notice a new one. The login cannot be read from it.
    #[serde(default)]
    pub login: String,
    /// YouTube said that this login is out of date.
    #[serde(default)]
    pub login_is_old: bool,
    /// How many videos in a row could not be made into shorts.
    #[serde(default)]
    pub failures: u32,
    /// Keys: "downloads" and the platform names.
    #[serde(default)]
    pub pauses: BTreeMap<String, Pause>,
    /// The day each problem was last reported, so it is reported once a day.
    #[serde(default)]
    pub reported: BTreeMap<String, NaiveDate>,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub videos: BTreeMap<String, Video>,
}

impl State {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(path)
            .with_context(|| format!("Could not read {}", path.display()))?;
        // Never start again from nothing here: that would post everything a second time.
        serde_json::from_str(&text).with_context(|| format!("{} is damaged", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        // Written next to the old file and then swapped in, so it is never half written.
        let temporary = path.with_extension("json.new");
        fs::write(&temporary, text)?;
        fs::rename(&temporary, path)
            .with_context(|| format!("Could not save {}", path.display()))?;
        Ok(())
    }

    pub fn posted_on(&self, platform: Platform, day: NaiveDate, zone: Tz) -> u32 {
        self.posted_at(platform, day, zone).len() as u32
    }

    /// The times of day at which shorts went out, the earliest first.
    pub fn posted_at(&self, platform: Platform, day: NaiveDate, zone: Tz) -> Vec<NaiveTime> {
        let mut times: Vec<NaiveTime> = self
            .clips
            .iter()
            .filter_map(|clip| clip.posts.get(&platform))
            .filter(|post| post.status == PostStatus::Posted)
            .map(|post| post.at.with_timezone(&zone))
            .filter(|at| at.date_naive() == day)
            .map(|at| at.time())
            .collect();
        times.sort();
        times
    }

    pub fn paused(&self, key: &str, now: DateTime<Utc>) -> Option<&Pause> {
        self.pauses.get(key).filter(|pause| pause.until > now)
    }

    pub fn pause(&mut self, key: &str, until: DateTime<Utc>, why: &str) {
        self.pauses.insert(key.to_string(), Pause { until, why: why.to_string() });
    }

    /// Drops what is no longer needed, so the file stays small.
    pub fn forget_old(&mut self, now: DateTime<Utc>, platforms: &[Platform]) {
        let old = now - Duration::days(45);
        self.clips.retain(|clip| clip.made > old || !clip.finished(platforms));
        self.pauses.retain(|_, pause| pause.until > now);
        let old_report = (now - Duration::days(30)).date_naive();
        self.reported.retain(|_, day| *day > old_report);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_videos_the_old_version_used_are_known() {
        let state: State = serde_json::from_str(include_str!("../state/state.json")).unwrap();
        assert_eq!(state.videos["_c2e1NcI3Sc"].status, VideoStatus::Used);
    }

    #[test]
    fn a_damaged_file_is_an_error_and_not_an_empty_start() {
        let folder = std::env::temp_dir().join(format!("mp-state-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("state.json");
        assert!(State::load(&path).unwrap().videos.is_empty());

        let mut state = State::default();
        state.pause("downloads", Utc::now() + Duration::hours(1), "test");
        state.save(&path).unwrap();
        assert!(State::load(&path).unwrap().paused("downloads", Utc::now()).is_some());

        fs::write(&path, "{ half a fi").unwrap();
        assert!(State::load(&path).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }
}
