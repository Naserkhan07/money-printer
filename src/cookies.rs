//! Keeps the YouTube login on GitHub fresh. The user signs in once, in a browser window of its own
//! on this computer. From there the cookies of youtube.com go straight into the secret on GitHub:
//! no password is ever seen or saved, and nothing is written to a file or shown.

use std::env;
use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket, client};

use crate::config::Config;
use crate::state::State;
use crate::tools::{answer, run, say, text_at, web};

const SECRET: &str = "YTDLP_COOKIES";
const TASK: &str = "Money Printer cookies";
const SIGN_IN: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https://www.youtube.com/";

/// Opens the window to sign in, sends the login to GitHub, and looks after it from then on.
pub fn setup(config: &Config) -> Result<()> {
    say("A browser window opens. Sign in to YouTube there with a SPARE Google account, not with\n\
         the one of your channel. Then close the window.");
    // How the browser ended does not matter: whether there is a login is looked at next.
    browser()?.arg(SIGN_IN).status().context("The browser could not be started")?;
    now(config)?;
    watch_every_hour(config)?;
    say(
        "Done. Once an hour this computer checks whether the bot needs a new login, and sends one\n\
         when it does. To end that: money-printer cookies stop",
    );
    Ok(())
}

/// Sends the login to GitHub now.
pub fn now(config: &Config) -> Result<()> {
    if !profile()?.exists() {
        bail!("Nobody has signed in yet. Start with: money-printer cookies setup");
    }
    let cookies = read_cookies()?;
    if !signed_in(&cookies)? {
        bail!(
            "The browser window is not signed in to YouTube, so the login on GitHub was left as it \
             is. Sign in again with: money-printer cookies setup"
        );
    }
    save_secret(config, SECRET, &cookie_file(&cookies))?;
    say(format!("The new YouTube login is on GitHub ({} cookies).", cookies.len()));
    Ok(())
}

/// Sends the login only when the bot on GitHub has found out that its own is too old.
pub fn watch(config: &Config) -> Result<()> {
    let mut command = Command::new("gh");
    command.current_dir(&config.root).args([
        "api",
        "repos/{owner}/{repo}/contents/state/state.json",
        "-H",
        "Accept: application/vnd.github.raw",
    ]);
    let done = run(&mut command, Duration::from_secs(60))?;
    if !done.ok {
        bail!("GitHub could not be asked: {}", done.err.trim());
    }
    let state: State = serde_json::from_str(&done.out).context("The state has a mistake in it")?;
    if state.login_is_old {
        return now(config);
    }
    say("The login on GitHub still works.");
    Ok(())
}

pub fn stop() -> Result<()> {
    let mut command = Command::new("schtasks");
    let done = run(command.args(["/Delete", "/F", "/TN", TASK]), Duration::from_secs(30))?;
    if !done.ok {
        bail!("{}", done.err.trim());
    }
    say(format!(
        "This computer does not look after the login any more. The browser with the login is in {}; \
         delete that folder to sign out here.",
        profile()?.display()
    ));
    Ok(())
}

// ---------------------------------------------------------------- the browser

/// A browser profile of its own, apart from the one the user browses with.
fn profile() -> Result<PathBuf> {
    let home = env::home_dir().context("This computer has no home folder")?;
    Ok(home.join(".money-printer").join("browser"))
}

fn browser() -> Result<Command> {
    let program = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .iter()
        .filter_map(|name| env::var_os(name).map(PathBuf::from))
        .flat_map(|folder| {
            ["Google/Chrome/Application/chrome.exe", "Microsoft/Edge/Application/msedge.exe"]
                .map(|file| folder.join(file))
        })
        .chain(["/usr/bin/google-chrome", "/usr/bin/chromium"].map(PathBuf::from))
        .find(|file| file.exists())
        .context("Neither Chrome nor Edge is on this computer")?;
    let folder = profile()?;
    fs::create_dir_all(&folder)?;
    let mut command = Command::new(program);
    command
        .arg(format!("--user-data-dir={}", folder.display()))
        .args(["--no-first-run", "--no-default-browser-check", "--disable-background-mode"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(command)
}

/// Opens YouTube without a window, so that it renews the login itself, and reads its cookies.
fn read_cookies() -> Result<Vec<Value>> {
    let port_file = profile()?.join("DevToolsActivePort");
    let _ = fs::remove_file(&port_file);
    let mut running = browser()?
        .args(["--headless=new", "--remote-debugging-port=0", "about:blank"])
        .spawn()
        .context("The browser could not be started")?;
    let result = talk(&port_file);
    end(&mut running);
    result
}

fn talk(port_file: &Path) -> Result<Vec<Value>> {
    let started = Instant::now();
    let address = loop {
        let text = fs::read_to_string(port_file).unwrap_or_default();
        if let Some((port, path)) = text.split_once('\n').filter(|(_, path)| !path.is_empty()) {
            break format!("127.0.0.1:{}{}", port.trim(), path.trim());
        }
        if started.elapsed() > Duration::from_secs(30) {
            bail!("The browser did not answer. Close its sign-in window if it is still open");
        }
        sleep(Duration::from_millis(200));
    };
    let stream = TcpStream::connect(address.split('/').next().unwrap_or_default())?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let (mut socket, _) = client(format!("ws://{address}"), stream)
        .map_err(|error| anyhow::anyhow!("The browser did not answer: {error}"))?;
    ask(&mut socket, 1, "Target.createTarget", json!({ "url": "https://www.youtube.com/" }))?;
    // The page needs a moment to renew the login.
    sleep(Duration::from_secs(15));
    let answer = ask(&mut socket, 2, "Storage.getCookies", json!({}))?;
    let _ = ask(&mut socket, 3, "Browser.close", json!({}));
    Ok(of_youtube(&answer))
}

fn ask(socket: &mut WebSocket<TcpStream>, id: u32, method: &str, what: Value) -> Result<Value> {
    let question = json!({ "id": id, "method": method, "params": what });
    socket.send(Message::text(question.to_string()))?;
    loop {
        let Message::Text(text) = socket.read()? else { continue };
        let answer: Value = serde_json::from_str(&text)?;
        if answer["id"] == id {
            if let Some(error) = answer.get("error") {
                bail!("The browser refused {method}: {}", text_at(error, "message"));
            }
            return Ok(answer["result"].clone());
        }
    }
}

fn end(running: &mut Child) {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        if matches!(running.try_wait(), Ok(Some(_))) {
            return;
        }
        sleep(Duration::from_millis(200));
    }
    let _ = running.kill();
    let _ = running.wait();
}

// ---------------------------------------------------------------- the cookies

/// Only what belongs to youtube.com; the rest of the Google account stays on this computer.
fn of_youtube(answer: &Value) -> Vec<Value> {
    let ours = |cookie: &&Value| {
        let domain = text_at(cookie, "domain");
        domain == "youtube.com" || domain.ends_with(".youtube.com")
    };
    answer["cookies"].as_array().into_iter().flatten().filter(ours).cloned().collect()
}

/// YouTube itself says on its page whether these cookies are a login.
fn signed_in(cookies: &[Value]) -> Result<bool> {
    if !cookies.iter().any(|cookie| text_at(cookie, "name") == "LOGIN_INFO") {
        return Ok(false);
    }
    let all: Vec<String> = cookies
        .iter()
        .map(|cookie| format!("{}={}", text_at(cookie, "name"), text_at(cookie, "value")))
        .collect();
    let page = web(Duration::from_secs(30))
        .get("https://www.youtube.com/")
        .header("Cookie", all.join("; "))
        .header("User-Agent", "Mozilla/5.0")
        .call();
    let page = answer(page).map_err(|why| anyhow::anyhow!("YouTube could not be asked: {why}"))?;
    Ok(page.text.contains("\"LOGGED_IN\":true"))
}

/// The form in which yt-dlp reads cookies.
fn cookie_file(cookies: &[Value]) -> String {
    let yes = |value: bool| if value { "TRUE" } else { "FALSE" };
    let mut text = String::from("# Netscape HTTP Cookie File\n");
    for cookie in cookies {
        let domain = text_at(cookie, "domain");
        let expires = cookie["expires"].as_f64().unwrap_or(0.0).max(0.0) as u64;
        text.push_str(&format!(
            "{domain}\t{}\t{}\t{}\t{expires}\t{}\t{}\n",
            yes(domain.starts_with('.')),
            text_at(cookie, "path"),
            yes(cookie["secure"] == true),
            text_at(cookie, "name"),
            text_at(cookie, "value"),
        ));
    }
    text
}

fn save_secret(config: &Config, name: &str, text: &str) -> Result<()> {
    let mut gh = Command::new("gh")
        .current_dir(&config.root)
        .args(["secret", "set", name, "--app", "actions"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not start gh. Install the GitHub CLI and run: gh auth login")?;
    gh.stdin.take().context("gh takes no input")?.write_all(text.as_bytes())?;
    let done = gh.wait_with_output()?;
    if !done.status.success() {
        bail!("GitHub did not take the login: {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    Ok(())
}

// ---------------------------------------------------------------- once an hour

fn watch_every_hour(config: &Config) -> Result<()> {
    if !cfg!(windows) {
        say("Let your computer start this once an hour: money-printer cookies watch");
        return Ok(());
    }
    // The program is copied, so that building it anew does not get in the way.
    let program = profile()?.with_file_name("money-printer.exe");
    fs::copy(env::current_exe()?, &program).context("The program could not be copied")?;
    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-Command", &task(&program, &config.root)]);
    let done = run(&mut command, Duration::from_secs(60))?;
    if !done.ok {
        bail!("Windows did not take the hourly task: {}", done.err.trim());
    }
    Ok(())
}

/// `conhost --headless` keeps a black window from flashing up every hour.
fn task(program: &Path, root: &Path) -> String {
    let quoted = |text: String| format!("'{}'", text.replace('\'', "''"));
    let arguments = format!(
        "--headless \"{}\" --folder \"{}\" cookies watch",
        program.display(),
        root.display()
    );
    format!(
        "$ErrorActionPreference = 'Stop'; \
         $what = New-ScheduledTaskAction -Execute 'conhost.exe' -Argument {}; \
         $when = New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(10) \
         -RepetitionInterval (New-TimeSpan -Hours 1); \
         $how = New-ScheduledTaskSettingsSet -StartWhenAvailable -AllowStartIfOnBatteries \
         -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 10); \
         Register-ScheduledTask -TaskName {} -Action $what -Trigger $when -Settings $how -Force",
        quoted(arguments),
        quoted(TASK.into())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser_answer() -> Value {
        json!({ "cookies": [
            { "name": "SID", "value": "a=b", "domain": ".youtube.com", "path": "/",
              "expires": 1830000000.5, "secure": true },
            { "name": "PREF", "value": "x", "domain": "www.youtube.com", "path": "/",
              "expires": -1, "secure": false },
            { "name": "SID", "value": "private", "domain": ".google.com", "path": "/" },
            { "name": "SID", "value": "private", "domain": ".notyoutube.com", "path": "/" },
        ]})
    }

    #[test]
    fn only_the_cookies_of_youtube_leave_the_computer() {
        let text = cookie_file(&of_youtube(&browser_answer()));
        assert_eq!(
            text,
            "# Netscape HTTP Cookie File\n\
             .youtube.com\tTRUE\t/\tTRUE\t1830000000\tSID\ta=b\n\
             www.youtube.com\tFALSE\t/\tFALSE\t0\tPREF\tx\n"
        );
    }

    #[test]
    fn a_browser_without_a_login_is_noticed() {
        assert!(!signed_in(&of_youtube(&browser_answer())).unwrap());
    }

    #[test]
    #[ignore = "needs Chrome or Edge and the internet"]
    fn a_real_browser_gives_its_cookies() {
        let cookies = read_cookies().unwrap();
        assert!(!cookies.is_empty());
        assert!(cookies.iter().all(|cookie| text_at(cookie, "domain").ends_with("youtube.com")));
    }

    #[test]
    fn folders_with_odd_names_do_not_break_the_task() {
        let text = task(Path::new("C:/It's me/money-printer.exe"), Path::new("C:/My bots"));
        assert!(
            text.contains("\"C:/It''s me/money-printer.exe\" --folder \"C:/My bots\""),
            "{text}"
        );
    }
}
