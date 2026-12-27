//! Keeps the YouTube login on GitHub fresh. The user signs in once, in a browser window of its own
//! on this computer. From there the cookies of youtube.com go straight into the secret on GitHub:
//! no password is ever seen or saved, and nothing is shown. GitHub then keeps the login fresh by
//! itself (`renew`); this computer only helps out when that did not work.

use std::env;
use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket, client};

use crate::config::Config;
use crate::state::State;
use crate::tools::{answer, run, say, text_at, web};
use crate::vault::{self, Login};

const SECRET: &str = "YTDLP_COOKIES";
const TASK: &str = "Money Printer cookies";
const SIGN_IN: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https://www.youtube.com/";

/// So often GitHub opens YouTube with the login.
const RENEW_AFTER: chrono::Duration = chrono::Duration::hours(3);

/// Opens the window to sign in, sends the login to GitHub, and looks after it from then on.
pub fn setup(root: &Path) -> Result<()> {
    say("A browser window opens. Sign in to YouTube there with a SPARE Google account, not with\n\
         the one of your channel. Then close the window.");
    // How the browser ended does not matter: whether there is a login is looked at next.
    browser(&profile()?)?.arg(SIGN_IN).status().context("The browser could not be started")?;
    now(root)?;
    watch_every_hour(root)?;
    say(
        "Done. Once an hour this computer checks whether the bot needs a new login, and sends one\n\
         when it does. To end that: money-printer cookies stop",
    );
    Ok(())
}

/// Sends the login to GitHub now.
pub fn now(root: &Path) -> Result<()> {
    if !profile()?.exists() {
        bail!("Nobody has signed in yet. Start with: money-printer cookies setup");
    }
    let cookies = read_cookies(&profile()?, &[])?;
    if !signed_in(&cookies)? {
        bail!(
            "The browser window is not signed in to YouTube, so the login on GitHub was left as it \
             is. Sign in again with: money-printer cookies setup"
        );
    }
    save_secret(root, SECRET, &cookie_file(&cookies))?;
    say(format!("The new YouTube login is on GitHub ({} cookies).", cookies.len()));
    Ok(())
}

/// Sends the login only when the bot on GitHub has found out that its own is too old.
/// This computer keeps the program it was set up with, while the bot goes on changing. So nothing
/// here reads `channels.toml`: a setting the old program does not know would stop it.
pub fn watch(root: &Path) -> Result<()> {
    let mut command = Command::new("gh");
    command.current_dir(root).args([
        "api",
        "repos/{owner}/{repo}/contents/state/state.json",
        "-H",
        "Accept: application/vnd.github.raw",
    ]);
    let done = run(&mut command, Duration::from_secs(60))?;
    if !done.ok {
        bail!("GitHub could not be asked: {}", done.err.trim());
    }
    let state: Value = serde_json::from_str(&done.out).context("The state has a mistake in it")?;
    if state["login_is_old"] == true {
        return now(root);
    }
    say("The login on GitHub still works.");
    Ok(())
}

/// Opens YouTube with the login every few hours, as a browser at home would be, and keeps what
/// YouTube renews. Runs on GitHub, so it needs no computer of the user.
pub fn renew(config: &Config) -> Result<()> {
    let user = &config.keys.youtube_cookies;
    let kept = vault::load(config);
    if user.trim().is_empty() {
        say("There is no YouTube login to renew.");
        return Ok(());
    }
    if let Some(login) = &kept
        && Utc::now() - login.renewed < RENEW_AFTER
    {
        say(format!("The YouTube login was renewed at {}.", login.renewed.format("%H:%M UTC")));
        return Ok(());
    }
    // The login of the user is the reserve for when the renewed one does not work any more.
    for login in kept.iter().map(|login| &login.cookies).chain([user]) {
        let before = from_file(login);
        let folder = config.work().join("browser");
        let _ = fs::remove_dir_all(&folder);
        let after = read_cookies(&folder, &before);
        let _ = fs::remove_dir_all(&folder);
        let after = after?;
        // Without an answer the new cookies are kept: YouTube may have ended the ones before.
        if !signed_in(&after).unwrap_or(true) {
            continue;
        }
        vault::save(config, &Login { renewed: Utc::now(), cookies: cookie_file(&after) })?;
        say(format!("The YouTube login is fresh again. Renewed: {}.", renewed(&before, &after)));
        if let Some(file) = env::var_os("GITHUB_OUTPUT") {
            writeln!(fs::OpenOptions::new().append(true).open(file)?, "renewed=true")?;
        }
        return Ok(());
    }
    say("YouTube has ended the login. The computer of the user has to send a new one.");
    // It looks for this note (see `watch`), and so hears of it before a download fails.
    let mut state = State::load(&config.state_file())?;
    state.login_is_old = true;
    state.save(&config.state_file())
}

/// The names of the cookies that YouTube changed; never what is in them.
fn renewed(before: &[Value], after: &[Value]) -> String {
    let same = |cookie: &&Value| {
        before.iter().any(|old| ["name", "domain", "value"].iter().all(|k| old[k] == cookie[k]))
    };
    let names: Vec<String> =
        after.iter().filter(|c| !same(c)).map(|cookie| text_at(cookie, "name")).collect();
    if names.is_empty() { "nothing".into() } else { names.join(", ") }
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

fn browser(folder: &Path) -> Result<Command> {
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
    fs::create_dir_all(folder)?;
    let mut command = Command::new(program);
    command
        .arg(format!("--user-data-dir={}", folder.display()))
        .args(["--no-first-run", "--no-default-browser-check", "--disable-background-mode"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(command)
}

/// Opens YouTube without a window, so that it renews the login itself, and reads its cookies.
/// A new browser is given the `login` first.
fn read_cookies(folder: &Path, login: &[Value]) -> Result<Vec<Value>> {
    let port_file = folder.join("DevToolsActivePort");
    let _ = fs::remove_file(&port_file);
    let mut running = browser(folder)?
        .args(["--headless=new", "--remote-debugging-port=0", "about:blank"])
        .spawn()
        .context("The browser could not be started")?;
    let result = talk(&port_file, login);
    end(&mut running);
    result
}

fn talk(port_file: &Path, login: &[Value]) -> Result<Vec<Value>> {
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
    if !login.is_empty() {
        let login: Vec<Value> = login.iter().map(for_browser).collect();
        ask(&mut socket, 1, "Storage.setCookies", json!({ "cookies": login }))?;
    }
    ask(&mut socket, 2, "Target.createTarget", json!({ "url": "https://www.youtube.com/" }))?;
    // The page needs a moment to renew the login.
    sleep(Duration::from_secs(if login.is_empty() { 15 } else { 45 }));
    let answer = ask(&mut socket, 3, "Storage.getCookies", json!({}))?;
    let _ = ask(&mut socket, 4, "Browser.close", json!({}));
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

/// The other way round.
fn from_file(text: &str) -> Vec<Value> {
    let cookie = |line: &str| {
        let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        let [domain, _, path, secure, expires, name, value] =
            line.split('\t').collect::<Vec<_>>().try_into().ok()?;
        let mut cookie = json!({
            "name": name, "value": value, "domain": domain, "path": path,
            "secure": secure == "TRUE",
        });
        if let Some(expires) = expires.parse::<f64>().ok().filter(|time| *time > 0.0) {
            cookie["expires"] = expires.into();
        }
        Some(cookie)
    };
    let cookies: Vec<Value> = text.lines().filter_map(cookie).collect();
    of_youtube(&json!({ "cookies": cookies }))
}

/// In the form in which a browser takes a cookie: when it is only for one address, it wants that
/// address and no domain.
fn for_browser(cookie: &Value) -> Value {
    let mut cookie = cookie.clone();
    let domain = text_at(&cookie, "domain");
    if !domain.starts_with('.') {
        cookie["url"] = format!("https://{domain}{}", text_at(&cookie, "path")).into();
        cookie["domain"] = Value::Null;
    }
    cookie.as_object_mut().into_iter().for_each(|parts| parts.retain(|_, part| !part.is_null()));
    cookie
}

fn save_secret(root: &Path, name: &str, text: &str) -> Result<()> {
    let mut gh = Command::new("gh")
        .current_dir(root)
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

fn watch_every_hour(root: &Path) -> Result<()> {
    if !cfg!(windows) {
        say("Let your computer start this once an hour: money-printer cookies watch");
        return Ok(());
    }
    // The program is copied, so that building it anew does not get in the way.
    let program = profile()?.with_file_name("money-printer.exe");
    fs::copy(env::current_exe()?, &program).context("The program could not be copied")?;
    let mut command = Command::new("powershell");
    command.args(["-NoProfile", "-Command", &task(&program, root)]);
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
    fn a_saved_login_can_be_given_to_a_browser() {
        let text = cookie_file(&of_youtube(&browser_answer()));
        let cookies =
            from_file(&format!("{text}#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tA\tb\r\n"));
        assert_eq!(cookies.len(), 3);
        assert_eq!(cookies[2]["value"], "b");
        assert_eq!(cookie_file(&cookies[..2]), text);
        let one_address = for_browser(&cookies[1]);
        assert_eq!(one_address["url"], "https://www.youtube.com/");
        assert!(one_address.get("domain").is_none());
        assert!(from_file("# nothing\n\n.google.com\tTRUE\t/\tTRUE\t0\tSID\tprivate").is_empty());
    }

    #[test]
    fn the_report_names_what_changed_but_not_its_value() {
        let before = of_youtube(&browser_answer());
        let mut after = before.clone();
        assert_eq!(renewed(&before, &after), "nothing");
        after[0]["value"] = "private".into();
        assert_eq!(renewed(&before, &after), "SID");
    }

    #[test]
    fn a_browser_without_a_login_is_noticed() {
        assert!(!signed_in(&of_youtube(&browser_answer())).unwrap());
    }

    #[test]
    #[ignore = "needs Chrome or Edge and the internet"]
    fn a_real_browser_gives_its_cookies() {
        let folder = env::temp_dir().join(format!("mp-browser-{}", std::process::id()));
        let given = [("mine", ".youtube.com"), ("here", "www.youtube.com")]
            .map(|(name, domain)| format!("{domain}\tTRUE\t/\tTRUE\t1893456000\t{name}\tvalue\n"));
        let cookies = read_cookies(&folder, &from_file(&given.concat())).unwrap();
        fs::remove_dir_all(folder).unwrap();
        assert!(cookies.iter().all(|cookie| text_at(cookie, "domain").ends_with("youtube.com")));
        let text = cookie_file(&cookies);
        assert!(text.contains("\tmine\tvalue\n") && text.contains("\there\tvalue\n"), "{text}");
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
