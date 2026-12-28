//! Settings. Everything that is not secret lives in `channels.toml`;
//! keys and passwords only ever come from the environment or `.env`.

use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::NaiveTime;
use chrono_tz::Tz;
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    YouTube,
    Instagram,
    Facebook,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::YouTube, Platform::Instagram, Platform::Facebook];
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Platform::YouTube => "YouTube",
            Platform::Instagram => "Instagram",
            Platform::Facebook => "Facebook",
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    accounts: Accounts,
    #[serde(default)]
    posting: Posting,
    #[serde(default)]
    clips: Clips,
    #[serde(default)]
    look: Look,
    #[serde(default)]
    ai: Ai,
    channels: Vec<Channel>,
}

/// The accounts the shorts are posted to. None of these numbers are secret.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accounts {
    pub youtube_channel_id: String,
    pub instagram_user_id: String,
    pub facebook_page_id: String,
    /// An account that is named in the caption of every reel, like `@someone`.
    #[serde(default)]
    pub instagram_tag: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Posting {
    /// The times of day at which a short goes out. An empty list switches a platform off.
    pub youtube: Vec<NaiveTime>,
    pub instagram: Vec<NaiveTime>,
    pub facebook: Vec<NaiveTime>,
    /// Nothing is posted between these two times. Empty when there is no such break.
    pub quiet: Vec<NaiveTime>,
    /// Fewer than this in a day is reported as a problem.
    pub minimum_per_day: u32,
    pub timezone: Tz,
    /// Seconds between two uploads to the same platform.
    pub gap_seconds: u64,
}

impl Posting {
    pub fn is_quiet(&self, time: NaiveTime) -> bool {
        matches!(self.quiet[..], [from, to] if (from..=to).contains(&time))
    }

    pub fn times(&self, platform: Platform) -> &[NaiveTime] {
        match platform {
            Platform::YouTube => &self.youtube,
            Platform::Instagram => &self.instagram,
            Platform::Facebook => &self.facebook,
        }
    }

    pub fn per_day(&self, platform: Platform) -> u32 {
        self.times(platform).len() as u32
    }
}

impl Default for Posting {
    fn default() -> Self {
        // Every hour from 10 to 21, for settings without any times.
        let hours: Vec<NaiveTime> =
            (10..22).filter_map(|hour| NaiveTime::from_hms_opt(hour, 0, 0)).collect();
        Self {
            youtube: hours.clone(),
            instagram: hours.clone(),
            facebook: hours,
            quiet: Vec::new(),
            minimum_per_day: 10,
            timezone: chrono_tz::Asia::Kolkata,
            gap_seconds: 20,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Clips {
    /// How many shorts are cut from one video.
    pub per_video: usize,
    pub seconds: f64,
    /// Only videos that came out in the last few days are used.
    pub newest_days: i64,
    /// Finished shorts kept in hand, so a bad day at YouTube does not stop the posting.
    pub keep_ready: usize,
    pub shortest_video_minutes: f64,
    pub longest_video_minutes: f64,
    /// How often the channels are checked for new videos.
    pub check_channels_minutes: i64,
}

impl Default for Clips {
    fn default() -> Self {
        Self {
            per_video: 4,
            seconds: 60.0,
            newest_days: 7,
            keep_ready: 12,
            shortest_video_minutes: 3.0,
            longest_video_minutes: 90.0,
            check_channels_minutes: 60,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Look {
    pub font_size: u32,
    /// The colors that take turns in the subtitles.
    pub colors: Vec<Color>,
    pub crf: u32,
    pub preset: String,
    pub thumbnail: Thumbnail,
}

/// What the thumbnail of a short shows.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Thumbnail {
    /// The best picture, with a few large words.
    Text,
    /// Only the best picture.
    Picture,
    /// The platforms take a picture themselves.
    Off,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            font_size: 65,
            colors: [0xFF2EFF, 0x2EFF2E, 0xFFFF1E, 0xFF2E2E, 0x1EFFFF].map(Color).to_vec(),
            crf: 22,
            preset: "veryfast".into(),
            thumbnail: Thumbnail::Picture,
        }
    }
}

/// A color, written like `"#FF2EFF"`: red, green, blue.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct Color(pub u32);

impl Color {
    pub const WHITE: Self = Self(0xFFFFFF);
    pub const BLACK: Self = Self(0x000000);

    fn parts(self) -> [u8; 3] {
        let [_, red, green, blue] = self.0.to_be_bytes();
        [red, green, blue]
    }

    /// This color with a share (0 to 1) of another one in it.
    pub fn mix(self, other: Self, share: f64) -> Self {
        let mut mixed = 0;
        for (mine, theirs) in self.parts().into_iter().zip(other.parts()) {
            let value = f64::from(mine) * (1.0 - share) + f64::from(theirs) * share;
            mixed = mixed << 8 | value.round() as u32;
        }
        Self(mixed)
    }

    /// The way subtitle files write it: blue, green, red.
    pub fn ass(self) -> String {
        let [red, green, blue] = self.parts();
        format!("&H{blue:02X}{green:02X}{red:02X}&")
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.strip_prefix('#')
            .filter(|digits| digits.len() == 6)
            .and_then(|digits| u32::from_str_radix(digits, 16).ok())
            .map(Self)
            .ok_or_else(|| format!("{text:?} is not a color like \"#FF2EFF\""))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ai {
    pub groq_model: String,
    pub whisper_model: String,
    pub gemini_model: String,
}

impl Default for Ai {
    fn default() -> Self {
        Self {
            groq_model: "qwen/qwen3.8-27b".into(),
            whisper_model: "whisper-large-v3-turbo".into(),
            gemini_model: "gemini-2.5-flash".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    pub name: String,
    pub id: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

/// Secrets. `Debug` never shows them.
#[derive(Clone, Default)]
pub struct Keys {
    pub groq: String,
    pub gemini: String,
    pub free_llm_base: String,
    pub free_llm_key: String,
    pub free_llm_model: String,
    pub instagram: String,
    pub facebook: String,
    pub youtube_token_file: PathBuf,
    pub youtube_client_file: PathBuf,
    /// The text of a `cookies.txt` export, for signing in to YouTube.
    pub youtube_cookies: String,
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Keys(hidden)")
    }
}

#[derive(Debug, Clone)]
pub struct Tools {
    pub ffmpeg: String,
    pub ffprobe: String,
    /// Tried in this order: when one copy of yt-dlp is broken, the next one takes over.
    pub yt_dlp: Vec<String>,
}

/// Where the services are. Only tests change these.
#[derive(Debug, Clone)]
pub struct Services {
    pub graph: String,
    pub google_api: String,
    pub groq: String,
    pub gemini: String,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            graph: "https://graph.facebook.com/v26.0".into(),
            google_api: "https://www.googleapis.com".into(),
            groq: "https://api.groq.com/openai/v1".into(),
            gemini: "https://generativelanguage.googleapis.com/v1beta/openai".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub root: PathBuf,
    pub accounts: Accounts,
    pub posting: Posting,
    pub clips: Clips,
    pub look: Look,
    pub ai: Ai,
    pub channels: Vec<Channel>,
    pub keys: Keys,
    pub tools: Tools,
    pub services: Services,
    pub rights_acknowledged: bool,
    /// A practice run posts nothing and keeps its notes apart from the real ones.
    pub practice: bool,
}

impl Config {
    pub fn load(root: &Path) -> Result<Self> {
        // A real environment variable wins over the .env file.
        let _ = dotenvy::from_path(root.join(".env"));
        let path = root.join("channels.toml");
        let text = fs::read_to_string(&path)
            .with_context(|| format!("Could not read {}", path.display()))?;
        let mut config = Self::parse(root, &text)?;

        let setting = |name: &str| env::var(name).unwrap_or_default().trim().to_string();
        let or =
            |value: String, other: &str| if value.is_empty() { other.to_string() } else { value };
        config.keys = Keys {
            groq: setting("GROQ_API_KEY"),
            gemini: setting("GEMINI_API_KEY"),
            free_llm_base: or(
                setting("FREE_LLM_BASE_URL"),
                "https://oai.endpoints.kepler.ai.cloud.ovh.net/v1",
            ),
            free_llm_key: setting("FREE_LLM_API_KEY"),
            free_llm_model: or(setting("FREE_LLM_MODEL"), "Meta-Llama-3_3-70B-Instruct"),
            instagram: setting("INSTAGRAM_ACCESS_TOKEN"),
            facebook: setting("FACEBOOK_ACCESS_TOKEN"),
            youtube_token_file: root.join(or(setting("YOUTUBE_TOKEN_FILE"), "youtube_token.json")),
            youtube_client_file: root
                .join(or(setting("YOUTUBE_CLIENT_SECRETS_FILE"), "client_secret.json")),
            youtube_cookies: {
                let text = env::var("YTDLP_COOKIES").unwrap_or_default();
                if text.trim().is_empty() {
                    fs::read_to_string(root.join("youtube_cookies.txt")).unwrap_or_default()
                } else {
                    text
                }
            },
        };
        config.tools = Tools {
            ffmpeg: or(setting("FFMPEG"), "ffmpeg"),
            ffprobe: or(setting("FFPROBE"), "ffprobe"),
            yt_dlp: or(setting("YT_DLP"), "yt-dlp")
                .split(',')
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect(),
        };
        config.rights_acknowledged =
            matches!(setting("RIGHTS_ACKNOWLEDGED").to_lowercase().as_str(), "true" | "1" | "yes");
        Ok(config)
    }

    /// Reads `channels.toml` without looking at the environment.
    pub fn parse(root: &Path, text: &str) -> Result<Self> {
        let file: File = toml::from_str(text).context("channels.toml has a mistake in it")?;
        let mut posting = file.posting;
        for times in [&mut posting.youtube, &mut posting.instagram, &mut posting.facebook] {
            times.sort();
        }
        let config = Self {
            root: root.to_path_buf(),
            accounts: file.accounts,
            posting,
            clips: file.clips,
            look: file.look,
            ai: file.ai,
            channels: file.channels,
            keys: Keys::default(),
            tools: Tools {
                ffmpeg: "ffmpeg".into(),
                ffprobe: "ffprobe".into(),
                yt_dlp: vec!["yt-dlp".into()],
            },
            services: Services::default(),
            rights_acknowledged: false,
            practice: false,
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        let posting = &self.posting;
        let tag = &self.accounts.instagram_tag;
        if !tag.is_empty() && !Regex::new(r"^@[A-Za-z0-9._]{1,30}$").unwrap().is_match(tag) {
            bail!("channels.toml: instagram_tag has to look like @someone, but is {tag:?}");
        }
        if !matches!(posting.quiet[..], []) && !matches!(posting.quiet[..], [from, to] if from < to)
        {
            bail!("channels.toml: posting.quiet has to be two times, the earlier one first");
        }
        for platform in self.platforms() {
            if let Some(time) = posting.times(platform).iter().find(|time| posting.is_quiet(**time))
            {
                bail!("channels.toml: {platform} has the time {time} inside posting.quiet");
            }
            let per_day = posting.per_day(platform);
            if per_day > 25 {
                bail!(
                    "channels.toml: more than 25 shorts a day on {platform} is not allowed there"
                );
            }
            if per_day < posting.minimum_per_day {
                bail!("channels.toml: {platform} gets fewer shorts than posting.minimum_per_day");
            }
        }
        if self.platforms().is_empty() {
            bail!("channels.toml: every platform is switched off");
        }
        if !(20.0..=90.0).contains(&self.clips.seconds) {
            bail!("channels.toml: clips.seconds has to be between 20 and 90 (Facebook's limit)");
        }
        if self.clips.per_video == 0 || self.clips.per_video > 8 {
            bail!("channels.toml: clips.per_video has to be between 1 and 8");
        }
        for channel in &self.channels {
            if channel.id.len() != 24 || !channel.id.starts_with("UC") {
                bail!("channels.toml: {} has a wrong channel id: {}", channel.name, channel.id);
            }
        }
        if self.active_channels().next().is_none() {
            bail!("channels.toml: no channel is switched on");
        }
        Ok(())
    }

    pub fn active_channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels.iter().filter(|channel| channel.enabled)
    }

    pub fn platforms(&self) -> Vec<Platform> {
        Platform::ALL.into_iter().filter(|platform| self.posting.per_day(*platform) > 0).collect()
    }

    pub fn state_file(&self) -> PathBuf {
        if self.practice {
            return self.work().join("state.json");
        }
        self.root.join("state").join("state.json")
    }

    pub fn work(&self) -> PathBuf {
        let work = self.root.join("work");
        if self.practice { work.join("practice") } else { work }
    }

    pub fn clips_folder(&self) -> PathBuf {
        self.work().join("clips")
    }

    pub fn links_file(&self) -> PathBuf {
        self.root.join("links.txt")
    }

    pub fn queue_folder(&self) -> PathBuf {
        self.root.join("queue")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIPPED: &str = include_str!("../channels.toml");

    #[test]
    fn the_shipped_settings_ask_for_at_least_ten_a_day_everywhere() {
        let config = Config::parse(Path::new("."), SHIPPED).unwrap();
        assert_eq!(config.platforms(), Platform::ALL);
        assert_eq!(config.posting.minimum_per_day, 10);
        assert!(Platform::ALL.iter().all(|platform| config.posting.per_day(*platform) >= 10));
    }

    #[test]
    fn exactly_the_creators_named_in_the_readme_are_switched_on() {
        let readme = include_str!("../README.md");
        let row = regex::Regex::new(r"\| \d+ \| \*\*(.+?)\*\* \| `(UC[\w-]{22})`").unwrap();
        let mut named: Vec<(String, String)> =
            row.captures_iter(readme).map(|c| (c[2].into(), c[1].into())).collect();
        let config = Config::parse(Path::new("."), SHIPPED).unwrap();
        let mut active: Vec<(String, String)> =
            config.active_channels().map(|c| (c.id.clone(), c.name.clone())).collect();
        named.sort();
        active.sort();
        assert_eq!(named.len(), 17);
        assert_eq!(named, active);
    }

    #[test]
    fn a_typo_in_the_settings_is_reported() {
        let text = SHIPPED.replace("minimum_per_day", "minimum_per_dya");
        assert!(Config::parse(Path::new("."), &text).is_err());
    }
}
