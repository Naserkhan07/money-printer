//! A short overview of the day, for GitHub's page of a run and for the command line.

use chrono::{DateTime, Utc};

use crate::config::Config;
use crate::schedule::local_day;
use crate::state::{PostStatus, State, VideoStatus};

pub fn markdown(config: &Config, state: &State, now: DateTime<Utc>) -> String {
    let posting = &config.posting;
    let today = local_day(now, posting);
    let local = |time: DateTime<Utc>| time.with_timezone(&posting.timezone).format("%d %b %H:%M");
    let mut out = format!(
        "## Money Printer, {}\n\n| Platform | Posted today | Yesterday | Ready | |\n|---|---|---|---|---|\n",
        local(now)
    );
    for platform in config.platforms() {
        let pause = state.paused(&platform.to_string(), now);
        let note = pause.map(|p| format!("waits until {}: {}", local(p.until), p.why));
        out.push_str(&format!(
            "| {platform} | {} of {} | {} | {} | {} |\n",
            state.posted_on(platform, today, posting.timezone),
            posting.per_day(platform),
            today.pred_opt().map_or(0, |day| state.posted_on(platform, day, posting.timezone)),
            state.clips.iter().filter(|clip| clip.wanted_on(platform)).count(),
            cell(&note.unwrap_or_default()),
        ));
    }
    let waiting =
        state.videos.values().filter(|video| video.status == VideoStatus::Waiting).count();
    out.push_str(&format!("\n{waiting} videos are waiting to be made into shorts."));
    if let Some(pause) = state.paused("downloads", now) {
        out.push_str(&format!(" No downloads until {}: {}", local(pause.until), pause.why));
    }
    out.push('\n');

    let mut posts: Vec<_> = state
        .clips
        .iter()
        .flat_map(|clip| {
            clip.posts.iter().map(move |(platform, post)| (post.at, platform, post, clip))
        })
        .filter(|(at, ..)| local_day(*at, posting) == today)
        .collect();
    posts.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    if !posts.is_empty() {
        out.push_str("\n### Today\n\n");
    }
    for (at, platform, post, clip) in posts {
        let result = match post.status {
            PostStatus::Posted => post.url.clone(),
            PostStatus::Uploading => "uploading".into(),
            PostStatus::Failed => format!("not yet: {}", post.error),
            PostStatus::GaveUp => format!("not posted: {}", post.error),
        };
        out.push_str(&format!("- {} {platform}: {} ({result})\n", local(at), cell(&clip.title)));
    }
    out
}

/// Text that cannot break out of a table or a line.
fn cell(text: &str) -> String {
    text.replace(['\n', '\r'], " ").replace('|', "/")
}
