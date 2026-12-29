//! Reading from YouTube: what is new on a channel, and downloading videos with yt-dlp.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::Value;

use crate::captions::{Line, Transcript, Word};
use crate::config::Config;
use crate::hindi::to_roman;
use crate::moments::Peak;
use crate::tools::{answer, run, say, shorten, text_at, web};
use crate::vault;

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub id: String,
    pub title: String,
    pub published: Option<DateTime<Utc>>,
}

/// Why a video could not be had.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// YouTube does not let this computer download at the moment.
    Refused(String),
    /// The video is said to be unavailable, but not why. Either it is gone, or YouTube refuses
    /// this computer without saying so.
    Unclear(String),
    /// This video will never work: private, only for members, too long…
    Unusable(String),
    /// Something else; it may work later.
    Failed(String),
}

impl Trouble {
    pub fn why(&self) -> &str {
        match self {
            Trouble::Refused(why)
            | Trouble::Unclear(why)
            | Trouble::Unusable(why)
            | Trouble::Failed(why) => why,
        }
    }
}

pub struct Video {
    pub file: PathBuf,
    pub title: String,
    pub channel: String,
    /// The graph "most replayed". Empty for most videos of the last days.
    pub heatmap: Vec<Peak>,
}

pub fn address(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// The video id in any kind of YouTube address.
pub fn id_in(address: &str) -> Option<String> {
    let pattern = r"^(?:https?://)?(?:www\.|m\.|music\.)?(?:youtube\.com/(?:watch\?(?:[^#\s]*&)?v=|shorts/|live/|embed/)|youtu\.be/)([\w-]{11})(?:[?&#/].*)?$";
    Some(Regex::new(pattern).unwrap().captures(address.trim())?[1].to_string())
}

/// Every channel has a list of its long videos only, without Shorts and live streams.
fn long_videos_of(channel: &str) -> String {
    format!("UULF{}", &channel[2..])
}

/// The newest long videos of a channel (up to 15). Needs no key and no login.
pub fn newest(channel: &str) -> Result<Vec<Found>, String> {
    // YouTube often answers 503 here, and a moment later the same question works.
    again(&[1, 2, 4, 8], || read_channel(channel))
}

/// Asks until there is an answer, with these breaks in between (in seconds).
fn again<T>(breaks: &[u64], ask: impl Fn() -> Result<T, String>) -> Result<T, String> {
    for seconds in breaks {
        if let Ok(answer) = ask() {
            return Ok(answer);
        }
        sleep(Duration::from_secs(*seconds));
    }
    ask()
}

fn read_channel(channel: &str) -> Result<Vec<Found>, String> {
    let agent = web(Duration::from_secs(30));
    let answer = answer(
        agent
            .get("https://www.youtube.com/feeds/videos.xml")
            .query("playlist_id", long_videos_of(channel))
            .call(),
    )?;
    if !answer.ok() {
        return Err(format!("YouTube answered {}", answer.status));
    }
    Ok(read_feed(&answer.text))
}

fn read_feed(xml: &str) -> Vec<Found> {
    let entry = Regex::new(r"(?s)<entry>(.*?)</entry>").unwrap();
    let inside = |text: &str, tag: &str| {
        let (_, rest) = text.split_once(&format!("<{tag}>"))?;
        let (value, _) = rest.split_once(&format!("</{tag}>"))?;
        Some(
            value
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#39;", "'")
                .replace("&amp;", "&"),
        )
    };
    entry
        .captures_iter(xml)
        .filter_map(|entry| {
            Some(Found {
                id: inside(&entry[1], "yt:videoId")?,
                title: inside(&entry[1], "title")?,
                published: inside(&entry[1], "published")
                    .and_then(|text| DateTime::parse_from_rfc3339(&text).ok())
                    .map(|time| time.to_utc()),
            })
        })
        .collect()
}

pub struct YtDlp<'a> {
    config: &'a Config,
    /// Which copy of yt-dlp to start with; moves on when one is broken.
    copy: Cell<usize>,
    /// The login that GitHub renewed itself, then the one of the user.
    logins: Vec<String>,
    /// How many of them are out of date, says YouTube. They are not used again in this run.
    old_logins: Cell<usize>,
}

impl<'a> YtDlp<'a> {
    pub fn new(config: &'a Config) -> Self {
        let logins = vault::load(config)
            .map(|login| login.cookies)
            .into_iter()
            .chain([config.keys.youtube_cookies.clone()])
            .filter(|login| !login.trim().is_empty())
            .collect();
        Self { config, copy: Cell::new(0), logins, old_logins: Cell::new(0) }
    }

    /// Downloads a video in up to 1080p into `folder`.
    pub fn download(&self, id: &str, folder: &Path) -> Result<Video, Trouble> {
        let clips = &self.config.clips;
        let (shortest, longest) =
            (clips.shortest_video_minutes * 60.0, clips.longest_video_minutes * 60.0);
        let filter =
            format!("!is_live & !is_upcoming & duration>={shortest} & duration<={longest}");
        let target = folder.join("source.%(ext)s");
        let out = self.call(
            &[
                "--no-playlist",
                "--no-simulate",
                "--no-progress",
                "--match-filters",
                &filter,
                "-f",
                "bv*[height<=1080]+ba/b[height<=1080]/b",
                "--merge-output-format",
                "mkv",
                "--concurrent-fragments",
                "4",
                "-o",
                &target.to_string_lossy(),
                "--print",
                "pre_process:%(.{duration,live_status,heatmap})j",
                "--print",
                "after_move:%(.{title,channel,uploader,filepath})j",
                &address(id),
            ],
            40 * 60,
        )?;
        let lines: Vec<Value> =
            out.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        let Some(done) = lines.iter().find(|line| line.get("filepath").is_some()) else {
            let about = lines.first().cloned().unwrap_or_default();
            let live = text_at(&about, "live_status");
            return Err(Trouble::Unusable(if live == "is_live" || live == "is_upcoming" {
                "it is a live stream".into()
            } else {
                format!(
                    "it is {:.0} minutes long",
                    about["duration"].as_f64().unwrap_or(0.0) / 60.0
                )
            }));
        };
        let channel = match text_at(done, "channel") {
            channel if channel.is_empty() => text_at(done, "uploader"),
            channel => channel,
        };
        Ok(Video {
            file: PathBuf::from(text_at(done, "filepath")),
            title: text_at(done, "title"),
            channel,
            heatmap: read_heatmap(&lines[0]["heatmap"]),
        })
    }

    /// YouTube's own automatic subtitles in the language of the video.
    pub fn subtitles(&self, id: &str, folder: &Path) -> Result<Transcript, Trouble> {
        let target = folder.join("subs");
        self.call(
            &[
                "--no-playlist",
                "--skip-download",
                "--write-auto-subs",
                "--sub-langs",
                ".*-orig",
                "--sub-format",
                "json3",
                "-o",
                &target.to_string_lossy(),
                &address(id),
            ],
            180,
        )?;
        let file = fs::read_dir(folder)
            .map_err(|error| Trouble::Failed(error.to_string()))?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ending| ending == "json3"))
            .ok_or_else(|| Trouble::Failed("this video has no subtitles".into()))?;
        let text = fs::read_to_string(file).map_err(|error| Trouble::Failed(error.to_string()))?;
        Ok(read_subtitles(&serde_json::from_str(&text).unwrap_or_default()))
    }

    /// None of the logins works any more.
    pub fn login_is_old(&self) -> bool {
        !self.logins.is_empty() && self.old_logins.get() == self.logins.len()
    }

    /// Runs yt-dlp. When this copy of it does not work, the next one gets its turn, and when a
    /// login is out of date, the next login.
    fn call(&self, arguments: &[&str], limit: u64) -> Result<String, Trouble> {
        let copies = &self.config.tools.yt_dlp;
        loop {
            let copy = self.copy.get();
            let login = self.old_logins.get();
            let result = self.call_copy(&copies[copy], arguments, limit);
            let another = login < self.old_logins.get() && !self.login_is_old();
            if another && result.is_err() {
                say("  The login that GitHub renewed is out of date, trying the one of the user.");
                continue;
            }
            match result {
                Err((trouble, true)) if copy + 1 < copies.len() => {
                    say(format!(
                        "  yt-dlp has a problem, trying the other version: {}",
                        trouble.why()
                    ));
                    self.copy.set(copy + 1);
                }
                Err((trouble, _)) => return Err(trouble),
                Ok(out) => return Ok(out),
            }
        }
    }

    /// The error also says whether yt-dlp itself seems to be broken.
    fn call_copy(
        &self,
        program: &str,
        arguments: &[&str],
        limit: u64,
    ) -> Result<String, (Trouble, bool)> {
        let failed = |why: String| (Trouble::Failed(why), false);
        let mut command = Command::new(program);
        command.args(["--js-runtimes", "node", "--socket-timeout", "30", "--retries", "3"]);
        if self.config.tools.ffmpeg.contains(['/', '\\']) {
            command.args(["--ffmpeg-location", &self.config.tools.ffmpeg]);
        }
        // yt-dlp writes into the file it is given, so it gets a copy.
        let cookies = self.config.work().join("cookies.txt");
        let login = self.logins.get(self.old_logins.get());
        if let Some(login) = login {
            fs::create_dir_all(self.config.work())
                .and_then(|()| fs::write(&cookies, login))
                .map_err(|error| failed(error.to_string()))?;
            command.arg("--cookies").arg(&cookies);
        }
        command.args(arguments);
        let result = run(&mut command, Duration::from_secs(limit));
        let _ = fs::remove_file(&cookies);
        let done = result.map_err(|error| (Trouble::Failed(format!("{error:#}")), true))?;

        if login.is_some() && done.err.contains("cookies are no longer valid") {
            self.old_logins.set(self.old_logins.get() + 1);
        }
        if done.ok {
            return Ok(done.out);
        }
        for hint in hints(&done.err) {
            say(format!("  yt-dlp: {hint}"));
        }
        Err(meaning(&done.err))
    }
}

/// What yt-dlp remarks before an error often tells the reason. Each remark once, and only a few.
fn hints(output: &str) -> Vec<String> {
    let mut hints: Vec<String> = Vec::new();
    for line in output.lines().filter(|line| line.starts_with("WARNING")) {
        let hint = shorten(line, 300);
        if !hints.contains(&hint) {
            hints.push(hint);
        }
    }
    hints.truncate(4);
    hints
}

/// Works out what an error of yt-dlp means, and whether yt-dlp itself is broken.
fn meaning(output: &str) -> (Trouble, bool) {
    let line = output
        .lines()
        .rev()
        .find(|line| line.starts_with("ERROR"))
        .or_else(|| output.trim().lines().last())
        .unwrap_or("yt-dlp stopped without a reason");
    let why = Regex::new(r"^ERROR:\s*(\[[^\]]+\]\s*)?([\w-]{11}:\s*)?").unwrap().replace(line, "");
    let why = shorten(&why, 220);
    let all = output.to_lowercase().replace('’', "'");
    let says = |words: &[&str]| words.iter().any(|word| all.contains(word));

    // Looked at first: YouTube also says "video unavailable" when it only wants a break.
    if says(&["not a bot", "error 429", "too many requests", "rate-limited", "error 403"])
        || says(&["try again later"])
    {
        return (Trouble::Refused(why), false);
    }
    if says(&[
        "private video",
        "video is private",
        "members-only",
        "join this channel",
        "confirm your age",
    ]) || says(&["age-restricted", "removed", "terminated", "copyright", "who has blocked it"])
        || says(&["not made this video available", "premieres in"])
        || says(&["live event will begin", "requires payment", "inappropriate for some users"])
    {
        return (Trouble::Unusable(why), false);
    }
    if says(&["video unavailable", "content isn't available", "content is not available"])
        || says(&["video isn't available", "video is not available"])
    {
        return (Trouble::Unclear(why), false);
    }
    let broken = says(&["traceback", "please report this issue", "unable to extract"])
        || says(&["requested format is not available", "keyerror", "no such option"]);
    (Trouble::Failed(why), broken)
}

fn read_heatmap(data: &Value) -> Vec<Peak> {
    let part = |part: &Value| {
        Some(Peak {
            start: part["start_time"].as_f64()?,
            end: part["end_time"].as_f64()?,
            strength: part["value"].as_f64()?,
        })
    };
    data.as_array().into_iter().flatten().filter_map(part).collect()
}

/// Reads YouTube's subtitle format, which has the time of every word.
fn read_subtitles(data: &Value) -> Transcript {
    let mut transcript = Transcript::default();
    for event in data["events"].as_array().into_iter().flatten() {
        let start = event["tStartMs"].as_f64().unwrap_or(0.0) / 1000.0;
        let end = start + event["dDurationMs"].as_f64().unwrap_or(0.0) / 1000.0;
        let mut line = String::new();
        for part in event["segs"].as_array().into_iter().flatten() {
            let text = text_at(part, "utf8");
            let word = text.trim();
            // "[Music]" and the like are not spoken.
            if word.is_empty() || (word.starts_with('[') && word.ends_with(']')) {
                continue;
            }
            let at = start + part["tOffsetMs"].as_f64().unwrap_or(0.0) / 1000.0;
            // Lines stay on screen while the next one is spoken, so a word ends with the next.
            if let Some(last) = transcript.words.last_mut() {
                last.end = last.end.min(at).max(last.start + 0.05);
            }
            let said = to_roman(word.trim_start_matches(">>").trim());
            if !said.is_empty() {
                transcript.words.push(Word { text: said, start: at, end: end.min(at + 1.0) });
            }
            line.push_str(&text);
        }
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() {
            if let Some(last) = transcript.lines.last_mut() {
                last.end = last.end.min(start);
            }
            transcript.lines.push(Line { text: line, start, end });
        }
    }
    transcript
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_ids_are_found_in_every_kind_of_address() {
        for address in [
            "https://www.youtube.com/watch?v=ADeL0lP2X1Q",
            "youtube.com/watch?list=PL1&v=ADeL0lP2X1Q&t=4",
            " https://youtu.be/ADeL0lP2X1Q?si=abc ",
            "https://m.youtube.com/shorts/ADeL0lP2X1Q",
        ] {
            assert_eq!(id_in(address).as_deref(), Some("ADeL0lP2X1Q"), "{address}");
        }
        for address in ["https://example.com/watch?v=ADeL0lP2X1Q", "# a note", "", "--exec evil"] {
            assert_eq!(id_in(address), None, "{address}");
        }
    }

    #[test]
    fn a_channel_that_does_not_answer_at_first_is_asked_again() {
        let asked = Cell::new(0);
        let answer = |works_at: u32| {
            asked.set(asked.get() + 1);
            if asked.get() >= works_at { Ok(()) } else { Err("503".to_string()) }
        };
        assert_eq!(again(&[0, 0, 0], || answer(3)), Ok(()));
        assert_eq!(asked.replace(0), 3);
        assert_eq!(again(&[0, 0, 0], || answer(9)), Err("503".to_string()));
        assert_eq!(asked.get(), 4);
    }

    #[test]
    fn the_feed_of_a_channel_is_read() {
        let xml = "<feed><title>Channel</title><entry><yt:videoId>ADeL0lP2X1Q</yt:videoId>\
                   <title>Cat &amp; dog</title><published>2026-12-24T17:00:06+00:00</published>\
                   </entry><entry><yt:videoId>broken</yt:videoId></entry></feed>";
        let found = read_feed(xml);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Cat & dog");
        assert!(found[0].published.is_some());
    }

    /// Real messages out of the logs of the old version.
    #[test]
    fn errors_are_told_apart() {
        let bot =
            "ERROR: [youtube] ADeL0lP2X1Q: Sign in to confirm you’re not a bot. Use --cookies";
        let (trouble, broken) = meaning(bot);
        assert!(
            matches!(&trouble, Trouble::Refused(why) if why.starts_with("Sign in")),
            "{trouble:?}"
        );
        assert!(!broken);
        let age = "ERROR: [youtube] ADeL0lP2X1Q: Sign in to confirm your age. This video may be inappropriate for some users.";
        assert!(matches!(meaning(age), (Trouble::Unusable(_), false)));
        let busy = "ERROR: [youtube] ADeL0lP2X1Q: Video unavailable. This content isn’t available, try again later. The current session has been rate-limited by YouTube";
        assert!(matches!(meaning(busy), (Trouble::Refused(_), false)));
        // On 26 December 2026 GitHub's computers got this answer for 228 good videos in a row.
        let silent =
            "ERROR: [youtube] ADeL0lP2X1Q: Video unavailable. This content isn’t available.";
        assert!(matches!(meaning(silent), (Trouble::Unclear(_), false)));
        let gone = "ERROR: [youtube] ADeL0lP2X1Q: Video unavailable. This video has been removed by the uploader";
        assert!(matches!(meaning(gone), (Trouble::Unusable(_), false)));
        let crash = "ERROR: ADeL0lP2X1Q: An extractor error has occurred. (caused by KeyError('x')); please report this issue on  https://github.com/yt-dlp";
        assert!(matches!(meaning(crash), (Trouble::Failed(_), true)));
        assert!(matches!(meaning(""), (Trouble::Failed(_), false)));
    }

    #[test]
    fn remarks_before_an_error_are_shown_once() {
        let output = "WARNING: a\nWARNING: a\n[youtube] x\nWARNING: b\nERROR: c";
        assert_eq!(hints(output), ["WARNING: a", "WARNING: b"]);
        assert!(hints("ERROR: c").is_empty());
    }

    #[test]
    fn subtitles_from_youtube_have_a_time_for_every_word() {
        let data = serde_json::json!({ "events": [
            { "tStartMs": 0, "dDurationMs": 5000, "segs": [
                { "utf8": "hello" }, { "utf8": " there", "tOffsetMs": 400 } ] },
            { "tStartMs": 1000, "dDurationMs": 10, "segs": [{ "utf8": "\n" }] },
            { "tStartMs": 1200, "dDurationMs": 3000, "segs": [
                { "utf8": "[Music]" }, { "utf8": " friend", "tOffsetMs": 300 } ] },
        ]});
        let transcript = read_subtitles(&data);
        let words: Vec<_> =
            transcript.words.iter().map(|w| (w.text.as_str(), w.start, w.end)).collect();
        assert_eq!(words, [("hello", 0.0, 0.4), ("there", 0.4, 1.4), ("friend", 1.5, 2.5)]);
        assert_eq!(transcript.lines.len(), 2);
        assert_eq!(transcript.lines[0].end, 1.2);
    }

    #[test]
    fn the_graph_of_what_was_replayed_may_be_missing() {
        let data = serde_json::json!([{ "start_time": 0.0, "end_time": 33.08, "value": 0.65 }]);
        assert_eq!(read_heatmap(&data), [Peak { start: 0.0, end: 33.08, strength: 0.65 }]);
        assert_eq!(read_heatmap(&Value::Null), []);
    }

    /// Only where a script can stand in for yt-dlp.
    #[test]
    #[cfg(unix)]
    fn when_the_renewed_login_is_out_of_date_the_one_of_the_user_takes_over() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("mp-logins-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let program = root.join("yt-dlp");
        let script = "#!/bin/sh\nwhile [ \"$1\" != --cookies ]; do shift; done\n\
            if grep -q old \"$2\"; then\n\
            echo 'WARNING: The provided YouTube account cookies are no longer valid.' >&2\n\
            echo 'ERROR: Sign in to confirm you are not a bot' >&2; exit 1; fi\ncat \"$2\"\n";
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = Config::parse(&root, include_str!("../channels.toml")).unwrap();
        config.tools.yt_dlp = vec![program.to_string_lossy().into_owned()];
        config.keys.youtube_cookies = "of the user".into();
        let renewed = |cookies: &str| {
            let login = vault::Login { renewed: Utc::now(), cookies: cookies.into() };
            vault::save(&config, &login).unwrap();
            YtDlp::new(&config)
        };

        assert_eq!(renewed("fresh").call(&[], 9).unwrap(), "fresh");
        let yt_dlp = renewed("old");
        assert_eq!(yt_dlp.call(&[], 9).unwrap(), "of the user");
        assert!(!yt_dlp.login_is_old());
        config.keys.youtube_cookies = "old too".into();
        let yt_dlp = YtDlp::new(&config);
        assert!(yt_dlp.call(&[], 9).is_err());
        assert!(yt_dlp.login_is_old());
        fs::remove_dir_all(root).unwrap();
    }
}
