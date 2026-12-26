//! The page at http://localhost:5050. Only this computer can open it.

use std::fs::{self, File};
use std::io::{Write, copy};
use std::sync::mpsc::Sender;
use std::thread;

use anyhow::{Result, anyhow};
use chrono::Utc;
use tiny_http::{Header, Method, Request, Response, Server};

use crate::config::Config;
use crate::schedule::{local_day, next_time};
use crate::state::{State, VideoStatus};
use crate::youtube::id_in;

const PORT: u16 = 5050;

pub fn open(config: Config, wake: Sender<()>) -> Result<String> {
    serve(config, wake, PORT)
}

fn serve(config: Config, wake: Sender<()>, port: u16) -> Result<String> {
    let server = Server::http(("127.0.0.1", port))
        .map_err(|error| anyhow!("the dashboard cannot start at port {port}: {error}"))?;
    let port = server.server_addr().to_ip().map_or(port, |address| address.port());
    thread::spawn(move || {
        for request in server.incoming_requests() {
            handle(&config, &wake, port, request);
        }
    });
    Ok(format!("http://localhost:{port}"))
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

/// Other web pages open in the browser must not be able to use this one.
fn is_own(request: &Request, port: u16) -> bool {
    let own = [format!("localhost:{port}"), format!("127.0.0.1:{port}")];
    let Some(host) = header(request, "Host").filter(|host| own.iter().any(|o| o == host)) else {
        return false;
    };
    *request.method() == Method::Get || header(request, "Origin") == Some(&format!("http://{host}"))
}

fn handle(config: &Config, wake: &Sender<()>, port: u16, mut request: Request) {
    let address = request.url().to_string();
    let path = address.split('?').next().unwrap_or_default();
    let result = if !is_own(&request, port) {
        Err((403, "not allowed".to_string()))
    } else {
        match (request.method(), path) {
            (Method::Get, "/") => page(config).map_err(|error| (500, format!("{error:#}"))),
            (Method::Post, "/link") => take_link(config, &mut request),
            (Method::Post, "/file") => take_file(config, &mut request, &address),
            (Method::Post, "/round") => Ok("ok".into()),
            _ => Err((404, "there is nothing here".into())),
        }
    };
    if result.is_ok() && *request.method() == Method::Post {
        let _ = wake.send(());
    }
    let (status, text) = match result {
        Ok(text) => (200, text),
        Err((status, text)) => (status, text),
    };
    let kind = Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap();
    let _ = request.respond(Response::from_string(text).with_status_code(status).with_header(kind));
}

type Reply = Result<String, (u16, String)>;

fn take_link(config: &Config, request: &mut Request) -> Reply {
    let mut text = String::new();
    let mut body = std::io::Read::take(request.as_reader(), 2000);
    let _ = std::io::Read::read_to_string(&mut body, &mut text);
    let id = id_in(&text).ok_or((400, "That is not a YouTube video.".to_string()))?;
    File::options()
        .append(true)
        .create(true)
        .open(config.links_file())
        .and_then(|mut file| write!(file, "\n{}", crate::youtube::address(&id)))
        .map_err(|error| (500, error.to_string()))?;
    Ok("ok".into())
}

fn take_file(config: &Config, request: &mut Request, address: &str) -> Reply {
    let name = crate::login::part(address, "name").unwrap_or_default();
    let name: String =
        name.chars().filter(|c| c.is_alphanumeric() || " ._-".contains(*c)).take(120).collect();
    let name = name.trim_matches(['.', ' ']);
    let ending = name.rsplit_once('.').map(|(_, ending)| ending.to_lowercase());
    if !ending.is_some_and(|ending| crate::engine::VIDEO_FILES.contains(&ending.as_str())) {
        return Err((400, "That is not a video file.".into()));
    }
    let folder = config.queue_folder();
    // The bot only takes files with a video ending, so it never sees one that is still arriving.
    let arriving = folder.join(format!("{name}.part"));
    fs::create_dir_all(&folder)
        .and_then(|()| copy(request.as_reader(), &mut File::create(&arriving)?))
        .and_then(|_| fs::rename(&arriving, folder.join(name)))
        .map_err(|error| (500, error.to_string()))?;
    Ok("ok".into())
}

fn safe(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(config: &Config) -> Result<String> {
    let state = State::load(&config.state_file())?;
    let now = Utc::now();
    let posting = &config.posting;
    let today = local_day(now, posting);
    let time = now.with_timezone(&posting.timezone);

    let activity = fs::read_to_string(config.work().join("activity.json")).unwrap_or_default();
    let activity: serde_json::Value = serde_json::from_str(&activity).unwrap_or_default();

    let mut platforms = String::new();
    for platform in config.platforms() {
        let posted = state.posted_on(platform, today, posting.timezone);
        let target = posting.per_day(platform);
        let ready = state.clips.iter().filter(|clip| clip.wanted_on(platform)).count();
        let next = next_time(posted, posting.times(platform))
            .map_or("Done for today".into(), |time| format!("Next at {}", time.format("%H:%M")));
        let pause = state.paused(&platform.to_string(), now).map_or(String::new(), |pause| {
            let until = pause.until.with_timezone(&posting.timezone).format("%d %b %H:%M");
            format!("<div class=\"pause\">Waits until {until}: {}</div>", safe(&pause.why))
        });
        platforms.push_str(&format!(
            "<div class=\"card\"><h2>{platform}</h2><div class=\"big\">{posted} of {target} today</div>\
             <div class=\"bar\"><div style=\"width:{}%\"></div></div>\
             <div class=\"sub\">{next} · {ready} shorts ready</div>{pause}</div>",
            (posted * 100 / target.max(1)).min(100)
        ));
    }

    let mut clips: Vec<_> = state
        .clips
        .iter()
        .filter_map(|clip| Some((clip.posted().map(|(_, post)| post.at).max()?, clip)))
        .collect();
    clips.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let mut posts: String = clips
        .iter()
        .take(30)
        .map(|(at, clip)| {
            let links: String = clip
                .posted()
                .map(|(platform, post)| {
                    let url = safe(&post.url);
                    format!("<a class=\"badge {platform}\" href=\"{url}\" target=\"_blank\" rel=\"noopener\">{platform}</a>")
                })
                .collect();
            let at = at.with_timezone(&posting.timezone).format("%d %b %H:%M");
            format!(
                "<tr><td><strong>{}</strong><div class=\"sub\">{at} · {}</div></td><td>{links}</td></tr>",
                safe(&clip.title),
                safe(&clip.channel)
            )
        })
        .collect();
    if posts.is_empty() {
        posts = "<tr><td class=\"sub\">Nothing has been posted yet.</td></tr>".into();
    }

    let channels: String = config
        .active_channels()
        .map(|channel| format!("<span class=\"tag\">{}</span>", safe(&channel.name)))
        .collect();
    let mut waiting: Vec<_> =
        state.videos.values().filter(|video| video.status == VideoStatus::Waiting).collect();
    waiting.sort_by_key(|video| (!video.first, std::cmp::Reverse(video.published)));
    let waiting: String =
        waiting.iter().take(12).map(|video| format!("<li>{}</li>", safe(&video.title))).collect();

    let mut html = include_str!("dashboard.html").to_string();
    let activity = activity["text"].as_str().unwrap_or("starting").trim().to_string();
    for (name, value) in [
        ("{{TIME}}", format!("{} ({})", time.format("%A, %d %B, %H:%M"), posting.timezone)),
        ("{{ACTIVITY}}", safe(&activity)),
        ("{{PLATFORMS}}", platforms),
        ("{{POSTS}}", posts),
        ("{{CHANNELS}}", channels),
        ("{{WAITING}}", waiting),
    ] {
        html = html.replace(name, &value);
    }
    Ok(html)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn the_page_works_and_strangers_are_turned_away() {
        let root = std::env::temp_dir().join(format!("mp-page-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let config = Config::parse(Path::new(&root), include_str!("../channels.toml")).unwrap();
        let (wake, woken) = channel();
        let address = serve(config, wake, 0).unwrap().replace("localhost", "127.0.0.1");
        let agent = crate::tools::web(std::time::Duration::from_secs(5));

        let page = agent.get(&address).call().unwrap().body_mut().read_to_string().unwrap();
        assert!(page.contains("0 of 12 today") && page.contains("MrBeast") && !page.contains("{{"));

        let post = |path: &str, origin: &str, body: &str| {
            let request = agent.post(format!("{address}{path}")).header("Origin", origin);
            request.send(body).unwrap().status().as_u16()
        };
        assert_eq!(post("/link", "https://evil.example", "https://youtu.be/ADeL0lP2X1Q"), 403);
        assert_eq!(post("/link", &address, "https://evil.example"), 400);
        assert!(woken.try_recv().is_err());
        assert_eq!(post("/link", &address, "https://youtu.be/ADeL0lP2X1Q"), 200);
        assert!(woken.recv().is_ok());
        let links = fs::read_to_string(root.join("links.txt")).unwrap();
        assert_eq!(links.trim(), "https://www.youtube.com/watch?v=ADeL0lP2X1Q");

        assert_eq!(post("/file?name=..%2F..%2Fmy%20film.mp4", &address, "film"), 200);
        assert_eq!(fs::read_to_string(root.join("queue").join("my film.mp4")).unwrap(), "film");
        assert_eq!(post("/file?name=evil.exe", &address, "x"), 400);
        fs::remove_dir_all(&root).unwrap();
    }
}
