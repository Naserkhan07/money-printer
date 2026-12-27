//! What Instagram and Facebook have in common: both are reached through Meta's Graph API.

use std::fs::{self, File};
use std::path::Path;
use std::thread;
use std::time::Duration;

use serde_json::Value;

use super::PostError;
use crate::tools::{Answer, answer, form, shorten, text_at, web};

pub struct Meta {
    agent: ureq::Agent,
    base: String,
    token: String,
    /// The pause between two looks at a video that is still being processed.
    pub wait: Duration,
}

/// Meta's word for "I got the file but could not process it in time".
pub const NOT_PROCESSED: &str = "ProcessingFailedError";

impl Meta {
    pub fn new(base: &str, token: &str) -> Self {
        Self {
            agent: web(Duration::from_secs(15 * 60)),
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
            wait: Duration::from_secs(5),
        }
    }

    /// The token travels in a header, so it can never show up in an address or a log.
    pub fn get(&self, path: &str, fields: &str) -> Result<Value, PostError> {
        let result = self
            .agent
            .get(format!("{}/{path}", self.base))
            .query("fields", fields)
            .header("Authorization", format!("Bearer {}", self.token))
            .call();
        read(answer(result))
    }

    pub fn send(&self, path: &str, form: &[(&str, &str)]) -> Result<Value, PostError> {
        let result = self
            .agent
            .post(format!("{}/{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .send_form(form.iter().copied());
        read(answer(result))
    }

    pub fn send_image(&self, path: &str, image: &Path) -> Result<Value, PostError> {
        let image = fs::read(image).map_err(|error| PostError::Failed(error.to_string()))?;
        let (kind, body) =
            form(&[("is_preferred", "true")], ("source", "cover.jpg", "image/jpeg"), &image);
        let result = self
            .agent
            .post(format!("{}/{path}", self.base))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Content-Type", kind)
            .send(&body[..]);
        read(answer(result))
    }

    /// Sends the video itself to the address Meta gave for it.
    ///
    /// Meta often refuses the first try with "Request processing failed" and takes the very same
    /// file when it is sent to the same address again.
    pub fn send_file(&self, address: &str, path: &Path) -> Result<(), PostError> {
        const TRIES: u32 = 3;
        let mut last = PostError::Failed("the video was not sent".into());
        for attempt in 0..TRIES {
            if attempt > 0 {
                thread::sleep(self.wait);
            }
            let file = File::open(path).map_err(|error| PostError::Failed(error.to_string()))?;
            let size = file.metadata().map(|data| data.len()).unwrap_or(0).to_string();
            let result = self
                .agent
                .post(address)
                .header("Authorization", format!("OAuth {}", self.token))
                .header("Content-Type", "application/octet-stream")
                .header("Content-Length", &size)
                .header("offset", "0")
                .header("file_size", &size)
                .send(file);
            match answer(result) {
                Ok(answer) if answer.ok() && answer.json()["success"] != false => return Ok(()),
                Ok(answer) => {
                    let again = answer.ok()
                        || answer.status == 408
                        || answer.status >= 500
                        || answer.text.contains(NOT_PROCESSED);
                    last = problem(&answer);
                    if !again {
                        return Err(last);
                    }
                }
                Err(why) => last = PostError::Failed(why),
            }
        }
        Err(last)
    }
}

fn read(result: Result<Answer, String>) -> Result<Value, PostError> {
    match result {
        Ok(answer) if answer.ok() => Ok(answer.json()),
        Ok(answer) => Err(problem(&answer)),
        Err(why) => Err(PostError::Failed(why)),
    }
}

/// Works out what an error answer from Meta means.
pub fn problem(answer: &Answer) -> PostError {
    let data = answer.json();
    let error = &data["error"];
    let code = error["code"].as_i64().unwrap_or(0);
    let why = [
        text_at(error, "error_user_msg"),
        text_at(error, "message"),
        if answer.text.contains(NOT_PROCESSED) { NOT_PROCESSED.into() } else { String::new() },
        text_at(&data["debug_info"], "message"),
        shorten(answer.text.trim(), 300),
    ]
    .into_iter()
    .find(|text| !text.is_empty())
    .unwrap_or_else(|| format!("error {}", answer.status));

    let all = answer.text.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| all.contains(word));

    // 368: Meta thinks the posting looks like spam and blocks it for a while.
    if code == 368 || says(&["temporarily blocked", "temporarily restricted"]) {
        return PostError::Limit { hours: 24, why };
    }
    if answer.status == 429
        || says(&["rate limit", "too many", "publishing limit", "request limit", "limit how often"])
        || says(&["30 api-published", "limit reached", "quota"])
        || ([4, 9, 17, 32, 613].contains(&code) && all.contains("limit"))
    {
        return PostError::Limit { hours: 3, why };
    }
    if code == 190 || code == 102 || answer.status == 401 {
        return PostError::Login(why);
    }
    PostError::Failed(why)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meaning(status: u16, text: &str) -> PostError {
        problem(&Answer { status, headers: Default::default(), text: text.into() })
    }

    #[test]
    fn errors_are_told_apart() {
        let expired = r#"{"error":{"message":"Error validating access token: Session has expired","code":190}}"#;
        assert!(matches!(meaning(400, expired), PostError::Login(_)));
        let spam = r#"{"error":{"message":"We limit how often you can post","code":368}}"#;
        assert!(matches!(meaning(400, spam), PostError::Limit { hours: 24, .. }));
        let busy = r#"{"error":{"message":"Application request limit reached","code":4}}"#;
        assert!(matches!(meaning(403, busy), PostError::Limit { hours: 3, .. }));
        let refused = r#"{"debug_info":{"retriable":false,"type":"ProcessingFailedError","message":"Request processing failed"}}"#;
        assert_eq!(meaning(400, refused), PostError::Failed(NOT_PROCESSED.into()));
    }
}
