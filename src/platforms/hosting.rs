//! A public address for a video or a thumbnail, for the minutes Instagram needs to fetch it: it is
//! put on a release page of this project's own GitHub repository and taken away again afterwards.
//! Only possible where GitHub gives the bot a key, which is in the GitHub workflow.

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::tools::{Answer, answer, text_at, web};

const TAG: &str = "shorts-for-instagram";

pub struct GitHubHost {
    agent: ureq::Agent,
    base: String,
    repository: String,
    token: String,
}

pub struct Hosted {
    pub address: String,
    id: String,
}

impl GitHubHost {
    pub fn new(base: &str, repository: &str, token: &str) -> Self {
        Self {
            agent: web(Duration::from_secs(5 * 60)),
            base: base.into(),
            repository: repository.into(),
            token: token.into(),
        }
    }

    /// GitHub sets these names in every workflow run; the key has to be passed on by the workflow.
    pub fn from_environment() -> Option<Self> {
        let value = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
        Some(Self::new(
            "https://api.github.com",
            &value("GITHUB_REPOSITORY")?,
            &value("GITHUB_TOKEN")?,
        ))
    }

    fn key(&self) -> String {
        format!("Bearer {}", self.token)
    }

    fn release(&self) -> Result<Value, String> {
        let releases = format!("{}/repos/{}/releases", self.base, self.repository);
        let found = answer(
            self.agent
                .get(format!("{releases}/tags/{TAG}"))
                .header("Authorization", self.key())
                .call(),
        )?;
        if found.ok() {
            return Ok(found.json());
        }
        let made = answer(
            self.agent.post(&releases).header("Authorization", self.key()).send_json(json!({
                "tag_name": TAG,
                "name": "Shorts on their way to Instagram",
                "body": "The bot puts a short here for a few minutes when Instagram has to fetch it.",
                "prerelease": true,
            })),
        )?;
        good(made).map(|answer| answer.json())
    }

    pub fn put(&self, file: &Path, name: &str) -> Result<Hosted, String> {
        let (ending, kind) = if file.extension().is_some_and(|ending| ending == "jpg") {
            ("jpg", "image/jpeg")
        } else {
            ("mp4", "video/mp4")
        };
        let release = self.release()?;
        let upload = text_at(&release, "upload_url");
        let upload = upload.split('{').next().unwrap_or_default();
        let video = File::open(file).map_err(|error| error.to_string())?;
        let size = video.metadata().map(|data| data.len()).unwrap_or(0).to_string();
        let made = answer(
            self.agent
                .post(format!("{upload}?name={name}.{ending}"))
                .header("Authorization", self.key())
                .header("Content-Type", kind)
                .header("Content-Length", &size)
                .send(video),
        )?;
        let made = good(made)?.json();
        let hosted =
            Hosted { address: text_at(&made, "browser_download_url"), id: text_at(&made, "id") };
        if hosted.address.is_empty() {
            return Err("GitHub gave no address for the video".into());
        }
        Ok(hosted)
    }

    pub fn remove(&self, hosted: &Hosted) {
        let _ = self
            .agent
            .delete(format!(
                "{}/repos/{}/releases/assets/{}",
                self.base, self.repository, hosted.id
            ))
            .header("Authorization", self.key())
            .call();
    }
}

fn good(answer: Answer) -> Result<Answer, String> {
    if answer.ok() {
        return Ok(answer);
    }
    let why = text_at(&answer.json(), "message");
    Err(format!("GitHub did not take the video: {} {why}", answer.status))
}
