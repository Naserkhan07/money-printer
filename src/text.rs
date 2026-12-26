//! The words that go with a short: title, descriptions and hashtags.

use regex::Regex;

use crate::tools::shorten;

/// What is known about the video a short was cut from.
pub struct Source<'a> {
    pub title: &'a str,
    pub channel: &'a str,
    /// Empty for a file from the queue folder.
    pub url: &'a str,
}

/// What the AI wrote about a short.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Words {
    pub title: String,
    pub description: String,
    pub caption: String,
    pub hashtags: Vec<String>,
}

/// Instagram's app allows five hashtags on a reel.
const HASHTAGS: usize = 5;

/// Plain text without hashtags and names of accounts, which only the program adds, and without the
/// two signs YouTube does not allow.
fn clean(text: &str) -> String {
    let hashtag = Regex::new(r"(^|\s)[#@][\w.]*\w").unwrap();
    let text = hashtag.replace_all(text, " ").replace(['<', '>'], "");
    let lines: Vec<String> =
        text.lines().map(|line| line.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    lines.join("\n").trim().to_string()
}

fn join(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts.iter().map(|part| part.trim()).filter(|p| !p.is_empty()).collect();
    parts.join("\n\n")
}

fn credit(source: &Source) -> String {
    if source.channel.is_empty() { String::new() } else { format!("Credit: {}", source.channel) }
}

pub fn youtube_title(title: &str) -> String {
    const TAG: &str = " #Shorts";
    let title = clean(title).replace('\n', " ");
    let title = if title.is_empty() { "Watch this".to_string() } else { title };
    let title = shorten(&title, 100 - TAG.len());
    format!("{}{TAG}", title.trim_end_matches([' ', '-', '|', ':']))
}

pub fn youtube_description(words: &Words, source: &Source) -> String {
    let from = if source.url.is_empty() {
        String::new()
    } else {
        format!("Source: {} — {}\n{}", clean(source.title), source.channel, source.url)
    };
    // YouTube shows the first three hashtags above the title.
    let hashtags = [vec!["#Shorts".to_string()], hashtags(&words.hashtags, &[], 0)].concat();
    join(&[&shorten(&clean(&words.description), 1200), &from, &hashtags.join(" ")])
}

pub fn instagram_caption(words: &Words, source: &Source, hashtags: &[String]) -> String {
    join(&[&shorten(&clean(&words.caption), 1200), &credit(source), &hashtags.join(" ")])
}

/// Names an account in a caption, above the hashtags. Done when the reel goes out, so that shorts
/// that were made earlier have it too.
pub fn with_tag(caption: &str, tag: &str) -> String {
    if tag.is_empty() || caption.to_lowercase().contains(&tag.to_lowercase()) {
        return caption.to_string();
    }
    match caption.rsplit_once("\n\n") {
        Some((text, hashtags)) if hashtags.starts_with('#') => join(&[text, tag, hashtags]),
        _ => join(&[caption, tag]),
    }
}

pub fn facebook_caption(words: &Words, source: &Source, hashtags: &[String]) -> String {
    join(&[
        &shorten(&clean(&words.title), 100),
        &shorten(&clean(&words.description), 1200),
        &credit(source),
        &hashtags.join(" "),
    ])
}

/// Used when no AI answers.
pub fn plain_words(source: &Source, number: usize) -> Words {
    let title = source.title.split('|').next().unwrap_or(source.title).trim();
    let text = if source.channel.is_empty() {
        title.to_string()
    } else {
        format!("{title}\n\nWatch the full video on the channel of {}.", source.channel)
    };
    Words {
        title: format!("{} (Part {number})", shorten(title, 75)),
        description: text.clone(),
        caption: text,
        hashtags: vec![],
    }
}

/// The hashtags in `instagram_hashtags.txt`: one on each line; other lines are notes.
pub fn read_hashtags(file: &str) -> Vec<String> {
    let whole = Regex::new(r"^#\w+$").unwrap();
    file.lines().map(str::trim).filter(|line| whole.is_match(line)).map(String::from).collect()
}

/// Three hashtags about the short, and the rest from the user's own list, different ones each time.
pub fn hashtags(about: &[String], own: &[String], turn: usize) -> Vec<String> {
    let about = about.iter().take(3).map(|tag| {
        let letters: String = tag.chars().filter(|c| c.is_alphanumeric() || *c == '_').collect();
        format!("#{}", letters.to_lowercase())
    });
    let start = if own.is_empty() { 0 } else { turn * 2 % own.len() };
    let own = own.iter().cycle().skip(start).take(own.len()).cloned();
    let mut tags: Vec<String> = Vec::new();
    for tag in about.chain(own) {
        if tag.len() > 1 && !tags.iter().any(|known| known.eq_ignore_ascii_case(&tag)) {
            tags.push(tag);
        }
        if tags.len() == HASHTAGS {
            break;
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: Source =
        Source { title: "Big <video>", channel: "Someone", url: "https://youtu.be/x" };

    #[test]
    fn titles_fit_and_always_end_with_shorts() {
        assert_eq!(youtube_title("He won! #shorts #fyp"), "He won! #Shorts");
        let long = youtube_title(&"बहुत लंबा ".repeat(40));
        assert!(long.chars().count() <= 100 && long.ends_with(" #Shorts"));
        assert_eq!(youtube_title(" "), "Watch this #Shorts");
    }

    #[test]
    fn every_text_names_the_creator() {
        let words = Words {
            title: "T".into(),
            description: "What happens. #viral".into(),
            caption: "Look <3 @stranger.x".into(),
            hashtags: vec!["#Chess".into()],
        };
        assert_eq!(
            youtube_description(&words, &SOURCE),
            "What happens.\n\nSource: Big video — Someone\nhttps://youtu.be/x\n\n#Shorts #chess"
        );
        let tags = ["#a".to_string(), "#b".to_string()];
        assert_eq!(instagram_caption(&words, &SOURCE, &tags), "Look 3\n\nCredit: Someone\n\n#a #b");
        assert_eq!(
            facebook_caption(&words, &SOURCE, &tags),
            "T\n\nWhat happens.\n\nCredit: Someone\n\n#a #b"
        );
    }

    #[test]
    fn an_account_is_named_once_and_above_the_hashtags() {
        assert_eq!(with_tag("Look\n\n#a #b", "@me.x"), "Look\n\n@me.x\n\n#a #b");
        assert_eq!(with_tag("Look\n\nCredit: A", "@me.x"), "Look\n\nCredit: A\n\n@me.x");
        assert_eq!(with_tag("Hi @Me.x\n\n#a", "@me.x"), "Hi @Me.x\n\n#a");
        assert_eq!(with_tag("Look\n\n#a", ""), "Look\n\n#a");
        assert_eq!(with_tag("", "@me.x"), "@me.x");
    }

    #[test]
    fn there_are_never_more_than_five_hashtags() {
        let own = read_hashtags(include_str!("../instagram_hashtags.txt"));
        assert!(own.len() > 10);
        let about = ["Mr Beast", "#viral", "third", "fourth"].map(String::from);
        for turn in 0..40 {
            let tags = hashtags(&about, &own, turn);
            assert_eq!(tags.len(), 5);
            assert_eq!(tags[..3], ["#mrbeast", "#viral", "#third"]);
        }
        assert_ne!(hashtags(&[], &own, 0), hashtags(&[], &own, 1));
        assert!(hashtags(&[], &[], 3).is_empty());
    }
}
