//! Small helpers: running other programs, talking to web services, telling the user things.

use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;
use ureq::http::{HeaderMap, Response};

// ---------------------------------------------------------------- telling

static ACTIVITY: Mutex<Option<PathBuf>> = Mutex::new(None);

/// From now on `say` also writes its last line to this file, for the dashboard.
pub fn show_activity_in(file: PathBuf) {
    *ACTIVITY.lock().unwrap() = Some(file);
}

pub fn say(text: impl AsRef<str>) {
    let text = text.as_ref();
    println!("{text}");
    if let Some(file) = ACTIVITY.lock().unwrap().as_ref() {
        let note = serde_json::json!({ "text": text, "at": chrono::Utc::now() });
        let _ = fs::write(file, note.to_string());
    }
}

/// The first `limit` characters (never half a letter).
pub fn shorten(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect::<String>().trim_end().to_string()
}

// ---------------------------------------------------------------- programs

pub struct Finished {
    pub ok: bool,
    pub out: String,
    pub err: String,
}

/// Runs a program and waits for it, but not longer than `limit`.
pub fn run(command: &mut Command, limit: Duration) -> Result<Finished> {
    let name = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Could not start {name}. Is it installed?"))?;
    let out = collect(child.stdout.take());
    let err = collect(child.stderr.take());

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{name} was stopped after {} minutes", limit.as_secs() / 60);
        }
        thread::sleep(Duration::from_millis(50));
    };
    let mut err = err.join().unwrap_or_default();
    if !status.success() && err.trim().is_empty() {
        err = format!("{name} stopped without a reason ({status})");
    }
    Ok(Finished { ok: status.success(), out: out.join().unwrap_or_default(), err })
}

fn collect(stream: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut stream) = stream {
            let _ = stream.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

// ---------------------------------------------------------------- web

pub fn web(limit: Duration) -> ureq::Agent {
    agent(limit, 5)
}

/// YouTube answers a half-finished upload with 308, which elsewhere means "go to another address".
pub fn web_without_redirects(limit: Duration) -> ureq::Agent {
    agent(limit, 0)
}

fn agent(limit: Duration, redirects: u32) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(limit))
        .max_redirects(redirects)
        .max_redirects_will_error(redirects > 0)
        .http_status_as_error(false)
        .user_agent(concat!("money-printer/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub text: String,
}

impl Answer {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }
}

/// Reads the whole answer. An `Err` means there was no answer at all.
pub fn answer(result: Result<Response<ureq::Body>, ureq::Error>) -> Result<Answer, String> {
    let response = result.map_err(|error| format!("no connection ({error})"))?;
    let (parts, mut body) = response.into_parts();
    let text = body
        .with_config()
        .limit(64 * 1024 * 1024)
        .lossy_utf8(true)
        .read_to_string()
        .map_err(|error| format!("the answer broke off ({error})"))?;
    Ok(Answer { status: parts.status.as_u16(), headers: parts.headers, text })
}

/// A form with one file in it, the way web pages send files.
pub fn form(
    fields: &[(&str, &str)],
    (name, file_name, kind): (&str, &str, &str),
    file: &[u8],
) -> (String, Vec<u8>) {
    let line = "----money-printer-7d9f2c41";
    let mut body = Vec::with_capacity(file.len() + 1024);
    for (name, value) in fields {
        body.extend(
            format!(
                "--{line}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .bytes(),
        );
    }
    body.extend(
        format!(
            "--{line}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{file_name}\"\r\n\
             Content-Type: {kind}\r\n\r\n"
        )
        .bytes(),
    );
    body.extend(file);
    body.extend(format!("\r\n--{line}--\r\n").bytes());
    (format!("multipart/form-data; boundary={line}"), body)
}

/// The text at `key`, or "" when it is not there. Numbers are turned into text.
pub fn text_at(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}
