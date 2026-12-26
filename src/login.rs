//! Getting the keys: signing in to YouTube, and a lasting key for Instagram and Facebook.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::BuildHasher;
use std::io::{Write, stdin, stdout};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::config::Config;
use crate::tools::{Answer, answer, text_at, web};

const SCOPES: [&str; 2] = [
    "https://www.googleapis.com/auth/youtube.upload",
    "https://www.googleapis.com/auth/youtube.readonly",
];

/// Letters nobody can guess; the standard library's hasher is seeded by the system.
fn secret_word() -> String {
    (0..3u8).map(|part| format!("{:016x}", RandomState::new().hash_one(part))).collect()
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

fn decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, others @ ..] = rest {
        let hex = others.get(..2).and_then(|two| std::str::from_utf8(two).ok());
        match hex.and_then(|two| u8::from_str_radix(two, 16).ok()) {
            Some(byte) if *first == b'%' => {
                bytes.push(byte);
                rest = &others[2..];
            }
            _ => {
                bytes.push(if *first == b'+' { b' ' } else { *first });
                rest = others;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// One value out of the part of an address after the question mark.
pub fn part(address: &str, name: &str) -> Option<String> {
    let (_, query) = address.split_once('?')?;
    query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('=').map(decode))
}

fn open_browser(address: &str) {
    let _ = if cfg!(windows) {
        Command::new("rundll32").args(["url.dll,FileProtocolHandler", address]).spawn()
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(address).spawn()
    } else {
        Command::new("xdg-open").arg(address).spawn()
    };
}

/// Opens Google's sign-in page and saves the permission to `youtube_token.json`.
pub fn youtube(config: &Config) -> Result<()> {
    let file = &config.keys.youtube_client_file;
    let text = fs::read_to_string(file).with_context(|| {
        format!("{} is missing. Download it from the Google Cloud Console first", file.display())
    })?;
    let data: Value = serde_json::from_str(&text).context("the client file is damaged")?;
    let client = if data["installed"].is_object() { &data["installed"] } else { &data["web"] };
    let (id, secret) = (text_at(client, "client_id"), text_at(client, "client_secret"));
    if id.is_empty() {
        bail!("{} is not a client file for a desktop app", file.display());
    }

    let server = tiny_http::Server::http("127.0.0.1:0")
        .map_err(|error| anyhow::anyhow!("could not wait for the answer: {error}"))?;
    let port = server.server_addr().to_ip().context("no port")?.port();
    let back = format!("http://localhost:{port}/");
    let state = secret_word();
    let address = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&access_type=offline\
         &prompt=consent&client_id={}&redirect_uri={}&scope={}&state={state}",
        encode(&id),
        encode(&back),
        encode(&SCOPES.join(" ")),
    );
    println!(
        "Sign in with the Google account of your channel. If no page opens, go to:\n\n{address}\n"
    );
    open_browser(&address);

    let code = loop {
        let Some(request) = server.recv_timeout(Duration::from_secs(10 * 60))? else {
            bail!("nobody signed in within ten minutes");
        };
        let asked = request.url().to_string();
        if part(&asked, "state").as_deref() != Some(&state) {
            let _ = request.respond(tiny_http::Response::empty(404));
            continue;
        }
        let code = part(&asked, "code");
        let words = if code.is_some() {
            "Done. You can close this page."
        } else {
            "You did not allow it. You can close this page."
        };
        let _ = request.respond(tiny_http::Response::from_string(words));
        break code.context("the permission was not given")?;
    };

    let reply = answer(
        web(Duration::from_secs(60)).post("https://oauth2.googleapis.com/token").send_form([
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &id),
            ("client_secret", &secret),
            ("redirect_uri", &back),
        ]),
    )
    .map_err(anyhow::Error::msg)?;
    let got = reply.json();
    let refresh = text_at(&got, "refresh_token");
    if !reply.ok() || refresh.is_empty() {
        bail!("Google did not give a lasting permission: {}", text_at(&got, "error_description"));
    }
    let saved = json!({
        "token": text_at(&got, "access_token"),
        "refresh_token": refresh,
        "token_uri": "https://oauth2.googleapis.com/token",
        "client_id": id,
        "client_secret": secret,
        "scopes": SCOPES,
    });
    let target = &config.keys.youtube_token_file;
    fs::write(target, serde_json::to_string_pretty(&saved)?)?;
    println!("Saved to {}.", target.display());
    println!("For GitHub, put the content of that file into the secret YOUTUBE_TOKEN_JSON.");
    Ok(())
}

/// Turns a key from the Graph API Explorer, which only works for an hour, into a lasting one.
pub fn meta(config: &Config) -> Result<()> {
    println!("First make a USER token in the Graph API Explorer, with these permissions:");
    println!("  {}\n", META_PERMISSIONS.join(", "));
    print!("App ID: ");
    stdout().flush()?;
    let mut app = String::new();
    stdin().read_line(&mut app)?;
    let secret = rpassword::prompt_password("App secret (not shown): ")?;
    let user = rpassword::prompt_password("User token (not shown): ")?;
    let key = lasting_page_key(
        &config.services.graph,
        &config.accounts.facebook_page_id,
        app.trim(),
        secret.trim(),
        user.trim(),
    )?;
    let file = config.root.join(".env");
    let text = fs::read_to_string(&file).unwrap_or_default();
    let text = with_setting(&text, "INSTAGRAM_ACCESS_TOKEN", &key);
    fs::write(&file, with_setting(&text, "FACEBOOK_ACCESS_TOKEN", &key))?;
    println!("Saved to {}. The app secret was not saved.", file.display());
    println!(
        "For GitHub, put the new value into both secrets, INSTAGRAM_ACCESS_TOKEN and FACEBOOK_ACCESS_TOKEN."
    );
    Ok(())
}

const META_PERMISSIONS: [&str; 5] = [
    "pages_show_list",
    "pages_read_engagement",
    "pages_manage_posts",
    "instagram_basic",
    "instagram_content_publish",
];

fn lasting_page_key(
    graph: &str,
    page: &str,
    app: &str,
    secret: &str,
    user: &str,
) -> Result<String> {
    let agent = web(Duration::from_secs(60));
    let good = |reply: Result<Answer, String>| -> Result<Value> {
        // The address holds the secret, so errors must not show it.
        let reply = reply.map_err(|_| anyhow::anyhow!("Meta could not be reached"))?;
        let data = reply.json();
        if reply.ok() {
            return Ok(data);
        }
        bail!("Meta answered: {}", text_at(&data["error"], "message"))
    };
    let long = good(answer(
        agent
            .get(format!("{graph}/oauth/access_token"))
            .query("grant_type", "fb_exchange_token")
            .query("client_id", app)
            .query("client_secret", secret)
            .query("fb_exchange_token", user)
            .call(),
    ))?;
    let key = format!("Bearer {}", text_at(&long, "access_token"));

    let given = good(answer(
        agent.get(format!("{graph}/me/permissions")).header("Authorization", &key).call(),
    ))?;
    let granted =
        |name: &str| {
            given["data"].as_array().into_iter().flatten().any(|item| {
                text_at(item, "permission") == name && text_at(item, "status") == "granted"
            })
        };
    let missing: Vec<&str> = META_PERMISSIONS.into_iter().filter(|name| !granted(name)).collect();
    if !missing.is_empty() {
        bail!("the user token lacks these permissions: {}", missing.join(", "));
    }

    let pages = good(answer(
        agent
            .get(format!("{graph}/me/accounts"))
            .query("fields", "id,name,access_token")
            .query("limit", "100")
            .header("Authorization", &key)
            .call(),
    ))?;
    pages["data"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|found| text_at(found, "id") == page)
        .map(|found| text_at(found, "access_token"))
        .filter(|key| !key.is_empty())
        .with_context(|| format!("this account does not manage the Facebook page {page}"))
}

/// The text of a .env file with one setting changed or added.
fn with_setting(text: &str, name: &str, value: &str) -> String {
    let start = format!("{name}=");
    let mut lines: Vec<String> =
        text.lines().filter(|line| !line.trim().starts_with(&start)).map(String::from).collect();
    lines.push(format!("{start}{value}"));
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platforms::fake::{self, json as reply};

    #[test]
    fn addresses_survive_the_round_trip() {
        let text = "4/0Ab_c d&e=ü";
        assert_eq!(decode(&encode(text)), text);
        assert_eq!(part("/?state=x&code=4%2F0A", "code").as_deref(), Some("4/0A"));
        assert_eq!(part("/favicon.ico", "code"), None);
        assert_ne!(secret_word(), secret_word());
    }

    #[test]
    fn a_setting_is_replaced_and_the_rest_is_kept() {
        assert_eq!(with_setting("A=1\nB=2\n", "A", "3"), "B=2\nA=3\n");
    }

    #[test]
    fn a_missing_permission_is_named() {
        let (address, _asked) = fake::serve(|_, request| {
            if request.path.starts_with("/oauth") {
                return reply(200, r#"{"access_token":"long"}"#);
            }
            assert_eq!(request.header("Authorization"), "Bearer long");
            reply(200, r#"{"data":[{"permission":"pages_show_list","status":"granted"}]}"#)
        });
        let error = lasting_page_key(&address, "12", "app", "secret", "user").unwrap_err();
        assert!(error.to_string().contains("instagram_content_publish"), "{error}");
    }
}
