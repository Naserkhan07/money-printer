mod ai;
mod captions;
mod config;
mod cookies;
mod dashboard;
mod engine;
mod hindi;
mod login;
mod media;
mod moments;
mod platforms;
mod report;
mod schedule;
mod state;
mod studio;
mod subtitles;
mod text;
mod thumbnail;
mod tools;
mod vault;
mod youtube;

use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command as Program, ExitCode};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use clap::{Parser, Subcommand};

use config::{Config, Platform};
use engine::Engine;
use platforms::facebook::Facebook;
use platforms::hosting::GitHubHost;
use platforms::instagram::Instagram;
use platforms::meta::Meta;
use platforms::youtube::{GoogleLogin, YouTube};
use platforms::{NoKey, Pretend, Uploader};
use state::State;
use studio::RealStudio;
use tools::say;

/// Turns new videos of chosen YouTube channels into shorts, and posts them every day.
#[derive(Parser)]
#[command(version, about)]
struct Arguments {
    /// The folder with channels.toml in it.
    #[arg(long, default_value = ".", global = true)]
    folder: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Do one round: post what is due, look for new videos, make new shorts.
    Run {
        /// Do everything except posting. The shorts stay in work/practice/clips.
        #[arg(long)]
        practice: bool,
        /// Start no new video after this many minutes.
        #[arg(long, default_value_t = 25)]
        minutes: u64,
    },
    /// Keep going on this computer, with the dashboard at http://localhost:5050.
    Start,
    /// See whether all programs, keys and channels work. Posts nothing.
    Check,
    /// Show what was posted and what is ready.
    Status,
    /// Get a key: "youtube" or "meta" (Instagram and Facebook).
    Login { place: Place },
    /// Look after the YouTube login of the bot on GitHub: "setup" once, then it keeps itself fresh.
    Cookies { what: Cookies },
}

#[derive(Clone, clap::ValueEnum)]
enum Cookies {
    /// Sign in once in a browser window, and let this computer look after the login every hour.
    Setup,
    /// Send the login to GitHub now.
    Now,
    /// Send the login to GitHub if the bot needs a new one.
    Watch,
    /// Do not look after the login any more.
    Stop,
    /// For the workflow on GitHub: keep the login fresh without a computer of the user.
    Renew,
}

#[derive(Clone, clap::ValueEnum)]
enum Place {
    Youtube,
    Meta,
}

fn main() -> ExitCode {
    match work() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(2),
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

/// False means it worked, but there is something the user has to look at.
fn work() -> Result<bool> {
    let arguments = Arguments::parse();
    let root = std::path::absolute(arguments.folder)?;
    if let Command::Cookies { what } = &arguments.command {
        match what {
            Cookies::Setup => cookies::setup(&root),
            Cookies::Now => cookies::now(&root),
            Cookies::Watch => cookies::watch(&root),
            Cookies::Stop => cookies::stop(),
            Cookies::Renew => cookies::renew(&Config::load(&root)?),
        }?;
        return Ok(true);
    }
    let mut config = Config::load(&root)?;
    match arguments.command {
        Command::Run { practice, minutes } => {
            config.practice = practice;
            let _lock = only_one(&config)?;
            round(&config, Duration::from_secs(minutes * 60))
        }
        Command::Start => start(&config),
        Command::Check => check(&config),
        Command::Status => {
            let state = State::load(&config.state_file())?;
            println!("{}", report::markdown(&config, &state, Utc::now()));
            Ok(true)
        }
        Command::Login { place: Place::Youtube } => login::youtube(&config).map(|()| true),
        Command::Login { place: Place::Meta } => login::meta(&config).map(|()| true),
        Command::Cookies { .. } => unreachable!("they are done above"),
    }
}

/// Two copies at the same time would post everything twice.
fn only_one(config: &Config) -> Result<File> {
    fs::create_dir_all(config.work())?;
    let file = File::create(config.work().join("lock"))?;
    file.try_lock()
        .map_err(|_| anyhow::anyhow!("the program is already running in this folder"))?;
    Ok(file)
}

fn uploaders<'a>(config: &'a Config, google: &'a GoogleLogin) -> Vec<Box<dyn Uploader + 'a>> {
    let meta = |key: &str| Meta::new(&config.services.graph, key);
    config
        .platforms()
        .into_iter()
        .map(|platform| -> Box<dyn Uploader + 'a> {
            if config.practice {
                return Box::new(Pretend(platform));
            }
            let (accounts, keys) = (&config.accounts, &config.keys);
            match platform {
                Platform::YouTube => Box::new(YouTube::new(
                    google,
                    &config.services.google_api,
                    &accounts.youtube_channel_id,
                )),
                Platform::Instagram if keys.instagram.is_empty() => {
                    Box::new(NoKey(platform, "INSTAGRAM_ACCESS_TOKEN"))
                }
                Platform::Instagram => Box::new(Instagram {
                    meta: meta(&keys.instagram),
                    user: accounts.instagram_user_id.clone(),
                    tag: accounts.instagram_tag.clone(),
                    host: GitHubHost::from_environment(),
                }),
                Platform::Facebook if keys.facebook.is_empty() => {
                    Box::new(NoKey(platform, "FACEBOOK_ACCESS_TOKEN"))
                }
                Platform::Facebook => Box::new(Facebook {
                    meta: meta(&keys.facebook),
                    page: accounts.facebook_page_id.clone(),
                }),
            }
        })
        .collect()
}

/// One round of work. False when there are new problems.
fn round(config: &Config, time_for_making: Duration) -> Result<bool> {
    if !config.rights_acknowledged {
        bail!(
            "Set RIGHTS_ACKNOWLEDGED=true (in .env, or in the GitHub workflow) once you have the \
             right to post shorts of these creators' videos."
        );
    }
    let google = GoogleLogin::from_file(&config.keys.youtube_token_file);
    let mut engine = Engine {
        state: State::load(&config.state_file())?,
        uploaders: uploaders(config, &google),
        studio: Box::new(RealStudio::new(config)),
        clock: Box::new(Utc::now),
        gap: Duration::from_secs(if config.practice { 0 } else { config.posting.gap_seconds }),
        time_for_making,
        problems: vec![],
        config,
    };
    let result = engine.round();

    let mut summary = report::markdown(config, &engine.state, Utc::now());
    if !engine.problems.is_empty() {
        summary.push_str("\n## Problems\n\n");
        for problem in &engine.problems {
            summary.push_str(&format!("- {problem}\n"));
        }
    }
    println!("\n{summary}");
    // GitHub shows what is written there on the page of the run.
    if let Some(page) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        let file = File::options().append(true).create(true).open(page);
        let _ = file.and_then(|mut file| file.write_all(summary.as_bytes()));
    }
    result.map(|()| engine.problems.is_empty())
}

fn start(config: &Config) -> Result<bool> {
    let _lock = only_one(config)?;
    tools::show_activity_in(config.work().join("activity.json"));
    let (wake, woken) = channel();
    let address = dashboard::open(config.clone(), wake)?;
    println!("Dashboard: {address}   (Ctrl+C stops the program)");
    loop {
        if let Err(error) = round(config, Duration::from_secs(60 * 60)) {
            say(format!("PROBLEM: {error:#}"));
        }
        say("Waiting for the next round.");
        match woken.recv_timeout(Duration::from_secs(10 * 60)) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => bail!("the dashboard has stopped"),
        }
    }
}

fn check(config: &Config) -> Result<bool> {
    let mut good = true;
    let mut show = |name: &str, result: Result<String, String>| {
        good &= result.is_ok();
        match result {
            Ok(text) => println!("  ok       {name}: {text}"),
            Err(text) => println!("  PROBLEM  {name}: {text}"),
        }
    };

    println!("Programs");
    let version = |program: &str, argument: &str| {
        let done = tools::run(Program::new(program).arg(argument), Duration::from_secs(60))
            .map_err(|error| format!("{error:#}"))?;
        Ok(done.out.lines().next().unwrap_or("found").chars().take(60).collect::<String>())
    };
    show("FFmpeg", version(&config.tools.ffmpeg, "-version"));
    show("FFprobe", version(&config.tools.ffprobe, "-version"));
    for program in &config.tools.yt_dlp {
        show(&format!("yt-dlp ({program})"), version(program, "--version"));
    }
    show("Node.js", version("node", "--version"));

    println!("Accounts");
    let google = GoogleLogin::from_file(&config.keys.youtube_token_file);
    for uploader in uploaders(config, &google) {
        let account = uploader.account().map_err(|error| error.why().to_string());
        show(&uploader.platform().to_string(), account);
    }

    println!("AI");
    let whisper = if config.keys.groq.is_empty() {
        Err("GROQ_API_KEY is missing; YouTube's own subtitles are used instead".to_string())
    } else {
        Ok("the key is there".to_string())
    };
    show("Whisper", whisper);
    for (name, result) in ai::Brain::new(config).check() {
        show(name, result.map(|()| "answers".to_string()));
    }

    println!("Channels");
    for channel in config.active_channels() {
        let result = youtube::newest(&channel.id).and_then(|videos| {
            let newest = videos.first().ok_or("it has no long videos")?;
            Ok(format!("newest is \"{}\"", newest.title))
        });
        show(&channel.name, result);
    }
    let state = State::load(&config.state_file()).context("the memory of the bot")?;
    println!("\n{} videos are known, {} shorts are waiting.", state.videos.len(), {
        let platforms = config.platforms();
        state.clips.iter().filter(|clip| !clip.finished(&platforms)).count()
    });
    Ok(good)
}
