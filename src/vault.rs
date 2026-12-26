//! Keeps the renewed YouTube login from one run on GitHub to the next. Others can get at the
//! storage of a public repository, so the login is locked with the secret it came from. When the
//! user puts a new login into the secret, the old one cannot be opened any more and is forgotten.

use std::fs;
use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use crate::config::Config;

const NONCE: usize = 12;

pub struct Login {
    pub renewed: DateTime<Utc>,
    /// In the form in which yt-dlp reads cookies.
    pub cookies: String,
}

fn file(config: &Config) -> PathBuf {
    config.root.join("work").join("login").join("youtube.bin")
}

/// The secret is a login with long random parts, so nobody can guess it.
fn lock(config: &Config) -> Option<ChaCha20Poly1305> {
    let secret = config.keys.youtube_cookies.trim();
    if secret.is_empty() {
        return None;
    }
    let key: [u8; 32] = Sha256::new()
        .chain_update("money-printer login 1\n")
        .chain_update(secret)
        .finalize()
        .into();
    Some(ChaCha20Poly1305::new(&Key::from(key)))
}

pub fn load(config: &Config) -> Option<Login> {
    let locked = fs::read(file(config)).ok()?;
    let (nonce, text) = locked.split_at_checked(NONCE)?;
    let nonce = Nonce::from(<[u8; NONCE]>::try_from(nonce).ok()?);
    let text = String::from_utf8(lock(config)?.decrypt(&nonce, text).ok()?).ok()?;
    let (renewed, cookies) = text.split_once('\n')?;
    Some(Login { renewed: renewed.parse().ok()?, cookies: cookies.into() })
}

pub fn save(config: &Config, login: &Login) -> Result<()> {
    let Some(lock) = lock(config) else { bail!("There is no login to lock this one with") };
    let mut nonce = [0; NONCE];
    getrandom::fill(&mut nonce).map_err(|error| anyhow!("No random numbers: {error}"))?;
    let text = format!("{}\n{}", login.renewed.to_rfc3339(), login.cookies);
    let text = lock
        .encrypt(&Nonce::from(nonce), text.as_bytes())
        .map_err(|_| anyhow!("The login could not be locked"))?;
    let file = file(config);
    fs::create_dir_all(file.with_file_name(""))?;
    fs::write(file, [&nonce[..], &text].concat())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_secret_opens_the_login() {
        let root = std::env::temp_dir().join(format!("mp-vault-{}", std::process::id()));
        let mut config = Config::parse(&root, include_str!("../channels.toml")).unwrap();
        let login = Login { renewed: Utc::now(), cookies: "SID\tvery private\n".into() };
        assert!(save(&config, &login).is_err(), "never without a lock");

        config.keys.youtube_cookies = "first secret\n".into();
        assert!(load(&config).is_none());
        save(&config, &login).unwrap();
        let locked = fs::read(file(&config)).unwrap();
        assert!(!String::from_utf8_lossy(&locked).contains("private"));
        let opened = load(&config).unwrap();
        assert_eq!((opened.renewed, opened.cookies), (login.renewed, login.cookies.clone()));
        save(&config, &login).unwrap();
        assert_ne!(fs::read(file(&config)).unwrap(), locked, "never locked the same way twice");

        config.keys.youtube_cookies = "second secret".into();
        assert!(load(&config).is_none());
        config.keys.youtube_cookies = "first secret".into();
        fs::write(file(&config), &locked[..20]).unwrap();
        assert!(load(&config).is_none());
        fs::remove_dir_all(root).unwrap();
    }
}
