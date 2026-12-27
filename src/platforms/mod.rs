//! Posting to the three platforms.

pub mod facebook;
pub mod hosting;
pub mod instagram;
pub mod meta;
pub mod youtube;

use std::path::Path;

use crate::config::Platform;
use crate::state::Clip;

#[derive(Debug, Clone, PartialEq)]
pub enum PostError {
    /// The platform wants a break. Not the fault of this short.
    Limit { hours: i64, why: String },
    /// The saved login does not work any more. Only the user can mend that.
    Login(String),
    /// This upload did not work.
    Failed(String),
}

impl PostError {
    pub fn why(&self) -> &str {
        match self {
            PostError::Limit { why, .. } | PostError::Login(why) | PostError::Failed(why) => why,
        }
    }
}

pub trait Uploader {
    fn platform(&self) -> Platform;
    /// The name of the account, which also proves that the login works.
    fn account(&self) -> Result<String, PostError>;
    /// Posts one short and returns its address.
    fn post(&self, file: &Path, clip: &Clip) -> Result<String, PostError>;
    /// Gives a short its thumbnail, where that is only possible after it was posted at `link`.
    fn thumbnail(&self, _link: &str, _image: &Path) -> Result<(), PostError> {
        Ok(())
    }
}

/// The number or name at the end of the address of a short.
fn id_in(link: &str) -> &str {
    link.trim_end_matches('/').rsplit('/').next().unwrap_or_default()
}

/// Stands in for a platform whose key is missing.
pub struct NoKey(pub Platform, pub &'static str);

impl Uploader for NoKey {
    fn platform(&self) -> Platform {
        self.0
    }

    fn account(&self) -> Result<String, PostError> {
        Err(PostError::Login(format!("{} is missing", self.1)))
    }

    fn post(&self, _file: &Path, _clip: &Clip) -> Result<String, PostError> {
        Err(PostError::Login(format!("{} is missing", self.1)))
    }
}

/// Stands in for a platform in a practice run.
pub struct Pretend(pub Platform);

impl Uploader for Pretend {
    fn platform(&self) -> Platform {
        self.0
    }

    fn account(&self) -> Result<String, PostError> {
        Ok("practice, nothing is posted".into())
    }

    fn post(&self, file: &Path, _clip: &Clip) -> Result<String, PostError> {
        Ok(format!("practice:{}", file.display()))
    }
}

#[cfg(test)]
pub mod fake {
    //! A tiny web server that plays YouTube, Meta or GitHub in the tests.

    use std::sync::mpsc::{Receiver, channel};
    use std::thread;

    pub struct Asked {
        pub method: String,
        pub path: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl Asked {
        pub fn text(&self) -> String {
            String::from_utf8_lossy(&self.body).into_owned()
        }

        pub fn header(&self, name: &str) -> &str {
            self.headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map_or("", |(_, value)| value)
        }
    }

    pub struct Reply(pub u16, pub String, pub Vec<(&'static str, String)>);

    pub fn json(status: u16, body: &str) -> Reply {
        Reply(status, body.into(), vec![])
    }

    /// Answers every request with `reply(own address, request)` and hands the requests out.
    pub fn serve(
        mut reply: impl FnMut(&str, &Asked) -> Reply + Send + 'static,
    ) -> (String, Receiver<Asked>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let address = format!("http://{}", server.server_addr());
        let own = address.clone();
        let (send, receive) = channel();
        thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = Vec::new();
                request.as_reader().read_to_end(&mut body).unwrap();
                let asked = Asked {
                    method: request.method().to_string(),
                    path: request.url().to_string(),
                    headers: request
                        .headers()
                        .iter()
                        .map(|h| (h.field.to_string(), h.value.to_string()))
                        .collect(),
                    body,
                };
                let Reply(status, text, headers) = reply(&own, &asked);
                let mut response = tiny_http::Response::from_string(text).with_status_code(status);
                for (key, value) in headers {
                    response.add_header(
                        tiny_http::Header::from_bytes(key.as_bytes(), value.as_bytes()).unwrap(),
                    );
                }
                // Handed out before the answer goes, so a test never looks too early.
                if send.send(asked).is_err() {
                    break;
                }
                let _ = request.respond(response);
            }
        });
        (address, receive)
    }

    pub fn clip() -> crate::state::Clip {
        crate::state::Clip {
            id: "abc-1".into(),
            video_id: "abc".into(),
            channel: "Someone".into(),
            number: 1,
            seconds: 60.0,
            title: "A title #Shorts".into(),
            youtube_description: "For YouTube".into(),
            instagram_caption: "Für Instagram & more".into(),
            facebook_caption: "For Facebook".into(),
            made: chrono::Utc::now(),
            posts: Default::default(),
        }
    }

    /// A small file to upload; every test gets its own.
    pub fn file(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("mp-{}-{name}.mp4", std::process::id()));
        std::fs::write(&path, vec![7u8; 5000]).unwrap();
        path
    }
}
