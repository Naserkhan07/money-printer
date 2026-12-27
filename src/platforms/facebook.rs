//! Facebook Reels on a Page.

use std::path::Path;
use std::thread;

use serde_json::Value;

use super::meta::Meta;
use super::{PostError, Uploader, id_in};
use crate::config::Platform;
use crate::state::Clip;
use crate::tools::text_at;

pub struct Facebook {
    pub meta: Meta,
    pub page: String,
}

enum Progress {
    Published(String),
    Broken(String),
    Working,
}

impl Facebook {
    fn progress(&self, video: &str) -> Result<Progress, PostError> {
        let answer = match self.meta.get(video, "status,permalink_url") {
            Ok(answer) => answer,
            // A new video is not known everywhere at once.
            Err(PostError::Failed(why)) if why.to_lowercase().contains("does not exist") => {
                return Ok(Progress::Working);
            }
            Err(error) => return Err(error),
        };
        let status = &answer["status"];
        let word = |value: &Value, key: &str| text_at(value, key).to_lowercase();
        let video_status = word(status, "video_status");
        if ["ready", "published"].contains(&video_status.as_str())
            || word(&status["publishing_phase"], "status") == "complete"
        {
            return Ok(Progress::Published(text_at(&answer, "permalink_url")));
        }
        let processing = &status["processing_phase"];
        if ["error", "failed"].contains(&video_status.as_str())
            || word(processing, "status") == "error"
        {
            return Ok(Progress::Broken(processing["error"].to_string()));
        }
        Ok(Progress::Working)
    }

    fn link(video: &str, given: &str) -> String {
        if given.starts_with("http") {
            given.to_string()
        } else if given.is_empty() {
            format!("https://www.facebook.com/reel/{video}")
        } else {
            format!("https://www.facebook.com/{}", given.trim_start_matches('/'))
        }
    }
}

impl Uploader for Facebook {
    fn platform(&self) -> Platform {
        Platform::Facebook
    }

    fn account(&self) -> Result<String, PostError> {
        let page = self.meta.get(&self.page, "id,name")?;
        if text_at(&page, "id") != self.page {
            return Err(PostError::Login("the Facebook key belongs to another page".into()));
        }
        Ok(text_at(&page, "name"))
    }

    fn post(&self, file: &Path, clip: &Clip) -> Result<String, PostError> {
        let reels = format!("{}/video_reels", self.page);
        let opened = self.meta.send(&reels, &[("upload_phase", "start")])?;
        let (video, address) = (text_at(&opened, "video_id"), text_at(&opened, "upload_url"));
        if video.is_empty() || address.is_empty() {
            return Err(PostError::Failed("Facebook did not open an upload".into()));
        }
        self.meta.send_file(&address, file)?;

        let finished = self.meta.send(
            &reels,
            &[
                ("upload_phase", "finish"),
                ("video_id", &video),
                ("video_state", "PUBLISHED"),
                ("description", &clip.facebook_caption),
            ],
        );
        if let Err(error) = finished {
            // The answer may have been lost after the reel went out. Look before saying it failed.
            thread::sleep(self.meta.wait);
            return match self.progress(&video) {
                Ok(Progress::Published(link)) => Ok(Self::link(&video, &link)),
                _ => Err(error),
            };
        }
        for _ in 0..120 {
            match self.progress(&video)? {
                Progress::Published(link) => return Ok(Self::link(&video, &link)),
                Progress::Broken(why) => {
                    return Err(PostError::Failed(format!("Facebook could not process it: {why}")));
                }
                Progress::Working => thread::sleep(self.meta.wait),
            }
        }
        // Accepted and still being worked on after ten minutes: it will appear.
        Ok(Self::link(&video, ""))
    }

    fn thumbnail(&self, link: &str, image: &Path) -> Result<(), PostError> {
        self.meta.send_image(&format!("{}/thumbnails", id_in(link)), image).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::fake::{self, json};
    use super::*;

    #[test]
    fn a_reel_is_posted() {
        let mut looks = 0;
        let (address, asked) = fake::serve(move |own, request| match request.path.as_str() {
            "/12/video_reels" if request.text().contains("start") => {
                json(200, &format!(r#"{{"video_id":"77","upload_url":"{own}/upload"}}"#))
            }
            path if path.starts_with("/77?") => {
                looks += 1;
                if looks == 1 {
                    json(200, r#"{"status":{"video_status":"processing"}}"#)
                } else {
                    json(200, r#"{"status":{"video_status":"ready"},"permalink_url":"/reel/77/"}"#)
                }
            }
            _ => json(200, r#"{"success":true}"#),
        });
        let mut meta = Meta::new(&address, "key");
        meta.wait = Duration::ZERO;
        let facebook = Facebook { meta, page: "12".into() };
        let link = facebook.post(&fake::file("fb"), &fake::clip()).unwrap();
        assert_eq!(link, "https://www.facebook.com/reel/77/");
        facebook.thumbnail(&link, &fake::file("fb-cover")).unwrap();
        let asked: Vec<_> = asked.try_iter().collect();
        let image = asked.iter().find(|a| a.path == "/77/thumbnails").unwrap().text();
        assert!(image.contains("name=\"is_preferred\"\r\n\r\ntrue\r\n"), "{image:.300}");
        assert!(image.contains("name=\"source\"; filename=\"cover.jpg\""));
        let finish = asked.iter().find(|a| a.text().contains("finish")).unwrap().text();
        assert!(finish.contains("video_state=PUBLISHED") && finish.contains("For+Facebook"));
    }
}
