//! YouTube: signing in with Google, and uploading Shorts.

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{PostError, Uploader, id_in};
use crate::config::Platform;
use crate::state::Clip;
use crate::tools::{Answer, answer, shorten, text_at, web, web_without_redirects};

/// The saved permission to use the channel, as Google's own tools write it.
pub struct GoogleLogin {
    agent: ureq::Agent,
    saved: Result<Value, String>,
    fresh: RefCell<Option<(String, Instant)>>,
}

impl GoogleLogin {
    pub fn from_file(path: &Path) -> Self {
        let saved = fs::read_to_string(path)
            .map_err(|_| format!("{} is missing", path.display()))
            .and_then(|text| {
                serde_json::from_str(&text).map_err(|_| format!("{} is damaged", path.display()))
            });
        Self { agent: web(Duration::from_secs(60)), saved, fresh: RefCell::new(None) }
    }

    /// A key that works for the next minutes.
    pub fn key(&self) -> Result<String, PostError> {
        if let Some((key, until)) = self.fresh.borrow().as_ref()
            && Instant::now() < *until
        {
            return Ok(key.clone());
        }
        let saved = self.saved.as_ref().map_err(|why| PostError::Login(why.clone()))?;
        let address = match text_at(saved, "token_uri") {
            address if address.is_empty() => "https://oauth2.googleapis.com/token".to_string(),
            address => address,
        };
        let answer = answer(self.agent.post(address).send_form([
            ("grant_type", "refresh_token"),
            ("refresh_token", text_at(saved, "refresh_token").as_str()),
            ("client_id", text_at(saved, "client_id").as_str()),
            ("client_secret", text_at(saved, "client_secret").as_str()),
        ]))
        .map_err(PostError::Failed)?;
        let data = answer.json();
        let key = text_at(&data, "access_token");
        if !answer.ok() || key.is_empty() {
            let why = [text_at(&data, "error_description"), text_at(&data, "error")]
                .into_iter()
                .find(|text| !text.is_empty())
                .unwrap_or_else(|| format!("error {}", answer.status));
            return Err(if answer.status >= 500 {
                PostError::Failed(why)
            } else {
                PostError::Login(why)
            });
        }
        let seconds = data["expires_in"].as_u64().unwrap_or(3600).saturating_sub(300);
        let until = Instant::now() + Duration::from_secs(seconds);
        *self.fresh.borrow_mut() = Some((key.clone(), until));
        Ok(key)
    }
}

pub struct YouTube<'a> {
    pub login: &'a GoogleLogin,
    pub agent: ureq::Agent,
    pub base: String,
    pub channel_id: String,
    pub wait: Duration,
}

impl<'a> YouTube<'a> {
    pub fn new(login: &'a GoogleLogin, base: &str, channel_id: &str) -> Self {
        Self {
            login,
            agent: web_without_redirects(Duration::from_secs(15 * 60)),
            base: base.into(),
            channel_id: channel_id.into(),
            wait: Duration::from_secs(5),
        }
    }

    fn open(&self, clip: &Clip, size: usize) -> Result<String, PostError> {
        let answer = answer(
            self.agent
                .post(format!("{}/upload/youtube/v3/videos", self.base))
                .query("uploadType", "resumable")
                .query("part", "snippet,status")
                .query("notifySubscribers", "false")
                .header("Authorization", format!("Bearer {}", self.login.key()?))
                .header("X-Upload-Content-Type", "video/mp4")
                .header("X-Upload-Content-Length", size.to_string())
                .send_json(json!({
                    "snippet": {
                        "title": clip.title,
                        "description": clip.youtube_description,
                        "categoryId": "22",
                    },
                    "status": { "privacyStatus": "public", "selfDeclaredMadeForKids": false },
                })),
        )
        .map_err(PostError::Failed)?;
        if !answer.ok() {
            return Err(problem(&answer));
        }
        answer
            .header("location")
            .map(String::from)
            .ok_or_else(|| PostError::Failed("YouTube gave no upload address".into()))
    }

    /// Sends the video, and goes on where it stopped when the connection breaks.
    fn send(&self, address: &str, video: &[u8]) -> Result<Value, PostError> {
        let size = video.len();
        let mut done = 0;
        let mut last = PostError::Failed("the video was not sent".into());
        for attempt in 0..5 {
            if attempt > 0 {
                thread::sleep(self.wait * attempt);
                let asked = answer(
                    self.agent
                        .put(address)
                        .header("Content-Range", format!("bytes */{size}"))
                        .send_empty(),
                );
                match asked {
                    Ok(answer) if answer.ok() => return Ok(answer.json()),
                    // "bytes=0-1234" says what has arrived; no such line means nothing has.
                    Ok(answer) if answer.status == 308 => {
                        done = answer
                            .header("range")
                            .and_then(|range| range.rsplit('-').next()?.parse::<usize>().ok())
                            .map_or(0, |end| end + 1);
                    }
                    Ok(answer) if answer.status < 500 => return Err(problem(&answer)),
                    Ok(_) => continue,
                    Err(why) => {
                        last = PostError::Failed(why);
                        continue;
                    }
                }
            }
            let sent = answer(
                self.agent
                    .put(address)
                    .header("Content-Type", "video/mp4")
                    .header("Content-Range", format!("bytes {done}-{}/{size}", size - 1))
                    .send(&video[done.min(size - 1)..]),
            );
            match sent {
                Ok(answer) if answer.ok() => return Ok(answer.json()),
                Ok(answer) if answer.status < 500 && answer.status != 308 => {
                    return Err(problem(&answer));
                }
                Ok(answer) => last = PostError::Failed(format!("error {}", answer.status)),
                Err(why) => last = PostError::Failed(why),
            }
        }
        Err(last)
    }
}

impl Uploader for YouTube<'_> {
    fn platform(&self) -> Platform {
        Platform::YouTube
    }

    fn account(&self) -> Result<String, PostError> {
        let answer = answer(
            self.agent
                .get(format!("{}/youtube/v3/channels", self.base))
                .query("part", "id,snippet")
                .query("mine", "true")
                .header("Authorization", format!("Bearer {}", self.login.key()?))
                .call(),
        )
        .map_err(PostError::Failed)?;
        if !answer.ok() {
            return Err(problem(&answer));
        }
        let data = answer.json();
        let channels = data["items"].as_array().cloned().unwrap_or_default();
        channels
            .iter()
            .find(|channel| text_at(channel, "id") == self.channel_id)
            .map(|channel| text_at(&channel["snippet"], "title"))
            .ok_or_else(|| PostError::Login("the YouTube login belongs to another channel".into()))
    }

    fn post(&self, file: &Path, clip: &Clip) -> Result<String, PostError> {
        let video = fs::read(file).map_err(|error| PostError::Failed(error.to_string()))?;
        if video.is_empty() {
            return Err(PostError::Failed("the video file is empty".into()));
        }
        let address = self.open(clip, video.len())?;
        let id = text_at(&self.send(&address, &video)?, "id");
        if id.is_empty() {
            return Err(PostError::Failed("YouTube took the video but gave no address".into()));
        }
        Ok(format!("https://www.youtube.com/shorts/{id}"))
    }

    /// YouTube asks to wait until it has worked on the short, or the thumbnail may be lost.
    fn thumbnail(&self, link: &str, image: &Path) -> Result<(), PostError> {
        let id = id_in(link);
        let image = fs::read(image).map_err(|error| PostError::Failed(error.to_string()))?;
        for _ in 0..36 {
            let asked = answer(
                self.agent
                    .get(format!("{}/youtube/v3/videos", self.base))
                    .query("part", "processingDetails")
                    .query("id", id)
                    .header("Authorization", format!("Bearer {}", self.login.key()?))
                    .call(),
            )
            .map_err(PostError::Failed)?;
            let status = &asked.json()["items"][0]["processingDetails"]["processingStatus"];
            if !asked.ok() || status == "succeeded" {
                break;
            }
            thread::sleep(self.wait);
        }
        let set = answer(
            self.agent
                .post(format!("{}/upload/youtube/v3/thumbnails/set", self.base))
                .query("videoId", id)
                .query("uploadType", "media")
                .header("Authorization", format!("Bearer {}", self.login.key()?))
                .header("Content-Type", "image/jpeg")
                .send(&image[..]),
        )
        .map_err(PostError::Failed)?;
        if set.ok() { Ok(()) } else { Err(problem(&set)) }
    }
}

/// Works out what an error answer from YouTube means.
pub fn problem(answer: &Answer) -> PostError {
    let data = answer.json();
    let error = &data["error"];
    let reason = text_at(&error["errors"][0], "reason");
    let why = match text_at(error, "message") {
        message if message.is_empty() => shorten(answer.text.trim(), 300),
        message => message,
    };
    let why = if reason.is_empty() { why } else { format!("{why} ({reason})") };
    match reason.as_str() {
        // The channel itself has reached YouTube's limit for one day.
        // It counts the last 24 hours, so there may be room for the next one soon.
        "uploadLimitExceeded" => PostError::Limit { hours: 1, why },
        "quotaExceeded" | "dailyLimitExceeded" => PostError::Limit { hours: 6, why },
        "rateLimitExceeded" | "userRateLimitExceeded" | "uploadRateLimitExceeded" => {
            PostError::Limit { hours: 1, why }
        }
        _ if answer.status == 401 => PostError::Login(why),
        _ => PostError::Failed(why),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::{self, Asked, Reply, json};
    use super::*;

    fn login(address: &str, name: &str) -> GoogleLogin {
        let path = std::env::temp_dir().join(format!("mp-{}-{name}.json", std::process::id()));
        let saved = json!({ "refresh_token": "r", "client_id": "i", "client_secret": "s",
                            "token_uri": format!("{address}/token") });
        fs::write(&path, saved.to_string()).unwrap();
        GoogleLogin::from_file(&path)
    }

    fn youtube<'a>(login: &'a GoogleLogin, address: &str) -> YouTube<'a> {
        YouTube { wait: Duration::ZERO, ..YouTube::new(login, address, "UCme") }
    }

    #[test]
    fn an_upload_that_breaks_off_goes_on_where_it_stopped() {
        let mut puts = 0;
        let (address, asked) = fake::serve(move |own, request: &Asked| {
            if request.path == "/token" {
                return json(200, r#"{"access_token":"fresh","expires_in":3600}"#);
            }
            if request.path.starts_with("/upload/youtube/v3/videos") {
                return Reply(200, String::new(), vec![("Location", format!("{own}/put"))]);
            }
            puts += 1;
            match puts {
                1 => json(503, "busy"),
                2 => Reply(308, String::new(), vec![("Range", "bytes=0-1999".into())]),
                _ => json(200, r#"{"id":"VIDEO"}"#),
            }
        });
        let login = login(&address, "resume");
        let link = youtube(&login, &address).post(&fake::file("yt"), &fake::clip()).unwrap();
        assert_eq!(link, "https://www.youtube.com/shorts/VIDEO");

        let asked: Vec<_> = asked.try_iter().collect();
        assert_eq!(asked[1].header("Authorization"), "Bearer fresh");
        let sent: Value = serde_json::from_str(&asked[1].text()).unwrap();
        assert_eq!(sent["snippet"]["title"], "A title #Shorts");
        assert_eq!(sent["status"]["privacyStatus"], "public");
        let rest = asked.last().unwrap();
        assert_eq!(rest.header("Content-Range"), "bytes 2000-4999/5000");
        assert_eq!(rest.body.len(), 3000);
    }

    #[test]
    fn a_full_channel_and_an_old_login_are_told_apart() {
        let (address, _asked) = fake::serve(|_, request| match request.path.as_str() {
            "/token" => json(200, r#"{"access_token":"fresh"}"#),
            _ => json(
                400,
                r#"{"error":{"message":"The user has exceeded the number of videos they may upload.","errors":[{"reason":"uploadLimitExceeded"}]}}"#,
            ),
        });
        let login = login(&address, "full");
        let error = youtube(&login, &address).post(&fake::file("full"), &fake::clip());
        assert!(matches!(error, Err(PostError::Limit { hours: 1, .. })), "{error:?}");

        let (address, _asked) = fake::serve(|_, _| {
            json(
                400,
                r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#,
            )
        });
        let login = super::tests::login(&address, "old");
        let error = youtube(&login, &address).account();
        assert_eq!(error, Err(PostError::Login("Token has been expired or revoked.".into())));
    }

    #[test]
    fn the_thumbnail_waits_until_the_short_is_ready() {
        let mut looks = 0;
        let (address, asked) = fake::serve(move |_, request: &Asked| {
            if request.path == "/token" {
                return json(200, r#"{"access_token":"fresh","expires_in":3600}"#);
            }
            if request.path.starts_with("/youtube/v3/videos") {
                looks += 1;
                let status = if looks < 3 { "processing" } else { "succeeded" };
                let details = json!({ "processingDetails": { "processingStatus": status } });
                return json(200, &json!({ "items": [details] }).to_string());
            }
            json(200, "{}")
        });
        let login = login(&address, "thumbnail");
        let image = fake::file("youtube-cover");
        let link = "https://www.youtube.com/shorts/VIDEO";
        youtube(&login, &address).thumbnail(link, &image).unwrap();
        let asked: Vec<Asked> = asked.try_iter().collect();
        assert_eq!(asked.iter().filter(|a| a.path.contains("processingDetails")).count(), 3);
        let last = asked.last().unwrap();
        assert!(last.path.starts_with("/upload/youtube/v3/thumbnails/set?videoId=VIDEO&"));
        assert_eq!((last.body.len(), last.header("Content-Type")), (5000, "image/jpeg"));
    }
}
