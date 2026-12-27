//! Instagram Reels.

use std::path::Path;
use std::thread;

use super::hosting::{GitHubHost, Hosted};
use super::meta::{Meta, NOT_PROCESSED};
use super::{PostError, Uploader};
use crate::config::Platform;
use crate::state::Clip;
use crate::text::with_tag;
use crate::tools::{say, text_at};

/// The reel was sent, but Instagram could not work with it. It was not published.
const BROKEN: &str = "Instagram could not process it";

pub struct Instagram {
    pub meta: Meta,
    pub user: String,
    /// The account named in every caption, or nothing.
    pub tag: String,
    /// Where Instagram can fetch a video itself when it does not accept the upload.
    pub host: Option<GitHubHost>,
}

impl Instagram {
    fn prepare(
        &self,
        clip: &Clip,
        how: (&str, &str),
        thumbnail: Option<&Hosted>,
    ) -> Result<(String, String), PostError> {
        // Without a thumbnail of its own: the picture in the middle of the video.
        let middle = format!("{}", (clip.seconds * 500.0) as u64);
        let cover = match thumbnail {
            Some(image) => ("cover_url", image.address.as_str()),
            None => ("thumb_offset", middle.as_str()),
        };
        let caption = with_tag(&clip.instagram_caption, &self.tag);
        let answer = self.meta.send(
            &format!("{}/media", self.user),
            &[
                ("media_type", "REELS"),
                how,
                ("caption", &caption),
                ("share_to_feed", "true"),
                cover,
            ],
        );
        let made = match (answer, thumbnail) {
            (Err(PostError::Failed(why)), Some(_)) => {
                say(format!("  Instagram did not take the thumbnail: {why}"));
                return self.prepare(clip, how, None);
            }
            (answer, _) => answer?,
        };
        let id = text_at(&made, "id");
        if id.is_empty() {
            return Err(PostError::Failed("Instagram did not open an upload".into()));
        }
        Ok((id, text_at(&made, "uri")))
    }

    fn upload(
        &self,
        file: &Path,
        clip: &Clip,
        thumbnail: Option<&Hosted>,
    ) -> Result<String, PostError> {
        let (id, address) = self.prepare(clip, ("upload_type", "resumable"), thumbnail)?;
        if address.is_empty() {
            return Err(PostError::Failed("Instagram gave no upload address".into()));
        }
        self.meta.send_file(&address, file)?;
        self.publish(&id)
    }

    fn let_instagram_fetch(
        &self,
        host: &GitHubHost,
        file: &Path,
        clip: &Clip,
        thumbnail: Option<&Hosted>,
    ) -> Result<String, PostError> {
        let hosted = host.put(file, &clip.id).map_err(PostError::Failed)?;
        let result = self
            .prepare(clip, ("video_url", &hosted.address), thumbnail)
            .and_then(|(id, _)| self.publish(&id));
        host.remove(&hosted);
        result
    }

    /// Instagram fetches the thumbnail itself, so it needs a public address for some minutes.
    fn lend_thumbnail(&self, file: &Path, clip: &Clip) -> Option<Hosted> {
        let host = self.host.as_ref()?;
        let image = file.with_extension("jpg");
        if !image.exists() {
            return None;
        }
        host.put(&image, &clip.id)
            .inspect_err(|why| say(format!("  Instagram gets no thumbnail: {why}")))
            .ok()
    }

    fn send(
        &self,
        file: &Path,
        clip: &Clip,
        thumbnail: Option<&Hosted>,
    ) -> Result<String, PostError> {
        match (self.upload(file, clip, thumbnail), &self.host) {
            (Err(PostError::Failed(why)), Some(host)) if why.contains(NOT_PROCESSED) => {
                say("  Instagram did not accept the upload; letting it fetch the video instead.");
                self.let_instagram_fetch(host, file, clip, thumbnail)
            }
            (result, _) => result,
        }
    }

    fn status(&self, id: &str) -> Result<(String, String), PostError> {
        let status = self.meta.get(id, "status_code,status")?;
        Ok((text_at(&status, "status_code"), text_at(&status, "status")))
    }

    fn publish(&self, id: &str) -> Result<String, PostError> {
        self.wait_until_ready(id)?;
        let published =
            self.meta.send(&format!("{}/media_publish", self.user), &[("creation_id", id)]);
        let media = match published {
            Ok(answer) => text_at(&answer, "id"),
            // The answer may have been lost after the reel went out. Look before saying it failed,
            // or it would be posted a second time.
            Err(error) => match self.status(id) {
                Ok((code, _)) if code == "PUBLISHED" => String::new(),
                _ => return Err(error),
            },
        };
        for _ in 0..3 {
            if media.is_empty() {
                break;
            }
            match self.meta.get(&media, "permalink").map(|answer| text_at(&answer, "permalink")) {
                Ok(link) if !link.is_empty() => return Ok(link),
                _ => thread::sleep(self.meta.wait),
            }
        }
        Ok("https://www.instagram.com/".into())
    }

    fn wait_until_ready(&self, id: &str) -> Result<(), PostError> {
        for _ in 0..120 {
            match self.status(id) {
                Ok((code, _)) if code == "FINISHED" => return Ok(()),
                Ok((code, detail)) if code == "ERROR" || code == "EXPIRED" => {
                    let detail = if detail.is_empty() { code } else { detail };
                    return Err(PostError::Failed(format!("{BROKEN}: {detail}")));
                }
                Ok(_) => {}
                // A new upload is not known everywhere at once.
                Err(PostError::Failed(why)) if why.to_lowercase().contains("does not exist") => {}
                Err(error) => return Err(error),
            }
            thread::sleep(self.meta.wait);
        }
        Err(PostError::Failed("Instagram took too long to process it".into()))
    }
}

impl Uploader for Instagram {
    fn platform(&self) -> Platform {
        Platform::Instagram
    }

    fn account(&self) -> Result<String, PostError> {
        let account = self.meta.get(&self.user, "id,username")?;
        if text_at(&account, "id") != self.user {
            return Err(PostError::Login("the Instagram key belongs to another account".into()));
        }
        Ok(format!("@{}", text_at(&account, "username")))
    }

    fn post(&self, file: &Path, clip: &Clip) -> Result<String, PostError> {
        let thumbnail = self.lend_thumbnail(file, clip);
        let mut result = self.send(file, clip, thumbnail.as_ref());
        // Nothing is public yet at that point, and the thumbnail may be the reason.
        if let (Err(PostError::Failed(why)), Some(_)) = (&result, &thumbnail)
            && why.starts_with(BROKEN)
        {
            say(format!("  {why}. Once more without the thumbnail."));
            result = self.send(file, clip, None);
        }
        if let (Some(host), Some(image)) = (&self.host, &thumbnail) {
            host.remove(image);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::fake::{self, Reply, json};
    use super::*;

    const REFUSED: &str = r#"{"debug_info":{"retriable":false,"type":"ProcessingFailedError","message":"Request processing failed"}}"#;

    fn instagram(address: &str) -> Instagram {
        let mut meta = Meta::new(address, "secret-key");
        meta.wait = Duration::ZERO;
        Instagram { meta, user: "17".into(), tag: "@me.x".into(), host: None }
    }

    fn usual(own: &str, path: &str) -> Reply {
        match path {
            "/17/media" => json(200, &format!(r#"{{"id":"55","uri":"{own}/upload/55"}}"#)),
            "/17/media_publish" => json(200, r#"{"id":"99"}"#),
            p if p.starts_with("/55?") => json(200, r#"{"status_code":"FINISHED"}"#),
            p if p.starts_with("/99?") => {
                json(200, r#"{"permalink":"https://www.instagram.com/reel/XY/"}"#)
            }
            _ => json(200, r#"{"success":true}"#),
        }
    }

    #[test]
    fn a_reel_refused_at_first_is_sent_to_the_same_place_again() {
        let mut uploads = 0;
        let (address, asked) = fake::serve(move |own, request| {
            if request.path == "/upload/55" {
                uploads += 1;
                if uploads == 1 {
                    return json(400, REFUSED);
                }
            }
            usual(own, &request.path)
        });
        let file = fake::file("again");
        let link = instagram(&address).post(&file, &fake::clip()).unwrap();
        assert_eq!(link, "https://www.instagram.com/reel/XY/");

        let asked: Vec<_> = asked.try_iter().collect();
        let paths: Vec<&str> = asked.iter().map(|a| a.path.split('?').next().unwrap()).collect();
        assert_eq!(
            paths,
            ["/17/media", "/upload/55", "/upload/55", "/55", "/17/media_publish", "/99"]
        );
        assert!(
            asked[0].text().contains("caption=F%C3%BCr+Instagram+%26+more%0A%0A%40me.x&"),
            "{}",
            asked[0].text()
        );
        assert_eq!(asked[1].body.len(), 5000);
        assert_eq!(asked[1].header("file_size"), "5000");
        assert_eq!(asked[1].header("Authorization"), "OAuth secret-key");
        assert!(asked.iter().all(|a| !a.path.contains("secret-key")));
    }

    #[test]
    fn a_reel_that_is_never_accepted_is_fetched_from_a_public_address() {
        let (address, asked) = fake::serve(|own, request| match request.path.as_str() {
            "/upload/55" => json(400, REFUSED),
            "/repos/me/mine/releases/tags/shorts-for-instagram" => {
                json(200, &format!(r#"{{"upload_url":"{own}/assets{{?name,label}}"}}"#))
            }
            "/assets?name=abc-1.mp4" => {
                json(201, &format!(r#"{{"id":8,"browser_download_url":"{own}/public.mp4"}}"#))
            }
            path => usual(own, path),
        });
        let mut instagram = instagram(&address);
        instagram.host = Some(GitHubHost::new(&address, "me/mine", "key"));
        let file = fake::file("fetch");
        assert!(instagram.post(&file, &fake::clip()).unwrap().contains("/reel/XY/"));

        let asked: Vec<_> = asked.try_iter().collect();
        assert_eq!(asked.iter().filter(|a| a.path == "/upload/55").count(), 3);
        assert!(asked.iter().any(|a| a.path == "/17/media" && a.text().contains("public.mp4")));
        // The public copy is taken away again.
        assert!(
            asked
                .iter()
                .any(|a| { a.method == "DELETE" && a.path == "/repos/me/mine/releases/assets/8" })
        );
    }

    #[test]
    fn a_reel_whose_answer_got_lost_counts_as_posted() {
        let mut published = false;
        let (address, asked) = fake::serve(move |own, request| {
            if request.path == "/17/media_publish" {
                published = true;
                return json(500, "gateway timeout");
            }
            if published && request.path.starts_with("/55?") {
                return json(200, r#"{"status_code":"PUBLISHED"}"#);
            }
            usual(own, &request.path)
        });
        let link = instagram(&address).post(&fake::file("answer"), &fake::clip()).unwrap();
        assert_eq!(link, "https://www.instagram.com/");
        assert_eq!(asked.try_iter().filter(|a| a.path == "/17/media_publish").count(), 1);
    }

    /// Posts a reel with a thumbnail and gives back what was asked of the platforms. `refuse` can
    /// answer instead of Instagram and is told how many reels were opened so far.
    fn with_thumbnail(
        name: &str,
        mut refuse: impl FnMut(usize, &str) -> Option<Reply> + Send + 'static,
    ) -> Vec<fake::Asked> {
        let mut opened = 0;
        let (address, asked) = fake::serve(move |own, request| {
            opened += usize::from(request.path == "/17/media");
            if let Some(reply) = refuse(opened, &request.path) {
                return reply;
            }
            match request.path.as_str() {
                "/repos/me/mine/releases/tags/shorts-for-instagram" => {
                    json(200, &format!(r#"{{"upload_url":"{own}/assets{{?name,label}}"}}"#))
                }
                "/assets?name=abc-1.jpg" => {
                    json(201, &format!(r#"{{"id":9,"browser_download_url":"{own}/cover.jpg"}}"#))
                }
                path => usual(own, path),
            }
        });
        let mut instagram = instagram(&address);
        instagram.host = Some(GitHubHost::new(&address, "me/mine", "key"));
        let file = fake::file(name).with_extension("mp4");
        for ending in ["mp4", "jpg"] {
            std::fs::write(file.with_extension(ending), [1; 5000]).unwrap();
        }
        assert!(instagram.post(&file, &fake::clip()).unwrap().contains("/reel/XY/"));
        let asked: Vec<_> = asked.try_iter().collect();
        assert_eq!(asked.iter().filter(|a| a.path == "/17/media_publish").count(), 1);
        let last = asked.last().unwrap();
        assert_eq!((&*last.method, &*last.path), ("DELETE", "/repos/me/mine/releases/assets/9"));
        asked.into_iter().filter(|a| a.path == "/17/media").collect()
    }

    #[test]
    fn the_thumbnail_is_lent_to_instagram() {
        let opened = with_thumbnail("cover", |_, _| None);
        assert_eq!(opened.len(), 1);
        let text = opened[0].text();
        assert!(text.contains("cover_url=") && text.contains("cover.jpg"), "{text}");
        assert!(!text.contains("thumb_offset"));
    }

    #[test]
    fn a_thumbnail_instagram_does_not_like_never_stops_the_reel() {
        let refused = with_thumbnail("cover-refused", |opened, path| {
            (opened == 1 && path == "/17/media")
                .then(|| json(400, r#"{"error":{"message":"bad cover","code":100}}"#))
        });
        let broken = with_thumbnail("cover-broken", |opened, path| {
            (opened == 1 && path.starts_with("/55?"))
                .then(|| json(200, r#"{"status_code":"ERROR"}"#))
        });
        for opened in [refused, broken] {
            assert_eq!(opened.len(), 2);
            assert!(opened[0].text().contains("cover_url="));
            let second = opened[1].text();
            assert!(second.contains("thumb_offset=") && !second.contains("cover_url"), "{second}");
        }
    }
}
