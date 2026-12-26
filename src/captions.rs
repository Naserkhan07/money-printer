//! The subtitles burned into every short: big white capitals with a thick black edge, where the
//! word being spoken pops up in red, green, yellow or cyan.

use serde_json::Value;

use crate::config::Look;
use crate::hindi::to_roman;

const WHITE: &str = "&H00FFFFFF&";
const BLACK: &str = "&H00000000&";
/// Each phrase uses the next font.
const FONTS: [&str; 5] = ["Impact", "Arial Black", "Trebuchet MS", "Verdana", "Arial"];
const OUTLINE: u32 = 5;
const SHADOW: u32 = 2;
/// Puts the text in the see-through area under the video, not over faces.
const MARGIN_BOTTOM: u32 = 260;
const MARGIN_SIDE: u32 = 50;
const WORDS_PER_LINE: usize = 3;
const LINES: usize = 2;
const LONGEST_GAP: f64 = 0.8;

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

/// One spoken sentence or phrase, used to choose the best moments.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Transcript {
    pub words: Vec<Word>,
    pub lines: Vec<Line>,
}

/// Reads the answer of Whisper (`verbose_json`), with or without times for single words.
pub fn from_whisper(data: &Value) -> Transcript {
    let number = |item: &Value, key: &str| item.get(key).and_then(Value::as_f64);
    let text = |item: &Value, key: &str| {
        item.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string()
    };
    let read_words = |items: &[Value]| -> Vec<Word> {
        items
            .iter()
            .filter_map(|item| {
                let text = to_roman(&text(item, "word"));
                let start = number(item, "start").unwrap_or(0.0);
                let end = number(item, "end").filter(|end| *end != 0.0).unwrap_or(start + 0.3);
                (!text.is_empty()).then(|| Word { text, start, end: end.max(start + 0.05) })
            })
            .collect()
    };

    let segments = data.get("segments").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut transcript = Transcript::default();
    for segment in &segments {
        let start = number(segment, "start").unwrap_or(0.0);
        let end = number(segment, "end").filter(|end| *end != 0.0).unwrap_or(start + 1.0);
        let text = text(segment, "text");
        if !text.is_empty() {
            transcript.lines.push(Line { text, start, end });
        }
    }

    if let Some(items) = data.get("words").and_then(Value::as_array) {
        transcript.words = read_words(items);
    }
    if transcript.words.is_empty() {
        for (segment, line) in segments.iter().zip(&transcript.lines) {
            match segment.get("words").and_then(Value::as_array) {
                Some(items) if !items.is_empty() => transcript.words.extend(read_words(items)),
                _ => transcript.words.extend(spread(&line.text, line.start, line.end)),
            }
        }
    }
    transcript
}

/// Shares the time of a phrase out between its words.
pub fn spread(text: &str, start: f64, end: f64) -> Vec<Word> {
    let roman = to_roman(text.trim());
    let words: Vec<&str> = roman.split_whitespace().collect();
    let step = (end - start).max(0.2) / words.len().max(1) as f64;
    words
        .iter()
        .enumerate()
        .map(|(index, word)| {
            let from = start + index as f64 * step;
            Word { text: (*word).to_string(), start: from, end: from + step }
        })
        .collect()
}

/// The words of one short, with times that start at the beginning of the short.
fn cut(words: &[Word], start: f64, seconds: f64) -> Vec<Word> {
    words
        .iter()
        .filter(|word| word.end > start && word.start < start + seconds)
        .map(|word| Word {
            text: word.text.clone(),
            start: (word.start - start).max(0.0),
            end: (word.end - start).min(seconds),
        })
        .filter(|word| word.end > word.start)
        .collect()
}

/// Groups words into phrases that are on screen together.
fn phrases(words: &[Word]) -> Vec<Vec<Word>> {
    let mut phrases: Vec<Vec<Word>> = Vec::new();
    for word in words {
        match phrases.last_mut() {
            Some(phrase)
                if phrase.len() < WORDS_PER_LINE * LINES
                    && word.start - phrase[phrase.len() - 1].end < LONGEST_GAP =>
            {
                phrase.push(word.clone());
            }
            _ => phrases.push(vec![word.clone()]),
        }
    }
    phrases
}

fn time(seconds: f64) -> String {
    let hundredths = (seconds.max(0.0) * 100.0).round_ties_even() as u64;
    let (seconds, hundredths) = (hundredths / 100, hundredths % 100);
    format!("{}:{:02}:{:02}.{hundredths:02}", seconds / 3600, seconds % 3600 / 60, seconds % 60)
}

/// `{`, `}` and `\` are commands in this subtitle format, so they may not come from a transcript.
fn shown(text: &str) -> String {
    text.replace(['{', '}', '\\'], "").to_uppercase()
}

/// The subtitle file (ASS) for one short. Empty when nothing is said.
pub fn subtitles(words: &[Word], start: f64, seconds: f64, look: &Look) -> String {
    let words = cut(words, start, seconds);
    if words.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "[Script Info]\n\
         ScriptType: v4.00+\n\
         PlayResX: 1080\n\
         PlayResY: 1920\n\
         ScaledBorderAndShadow: yes\n\
         \n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, \
         BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, \
         BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,{},{},{WHITE},&H000000FF,{BLACK},&H80000000,1,0,0,0,100,100,1.5,0,1,\
         {OUTLINE},{SHADOW},2,{MARGIN_SIDE},{MARGIN_SIDE},{MARGIN_BOTTOM},1\n\
         \n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        look.font, look.font_size
    );

    let mut colors = look.highlight_colors.iter().cycle();
    for (phrase, font) in phrases(&words).iter().zip(FONTS.iter().cycle()) {
        let phrase_end = (phrase[0].start + 0.3).max(phrase[phrase.len() - 1].end);
        for (spoken, word) in phrase.iter().enumerate() {
            let mut until = phrase.get(spoken + 1).map_or(phrase_end, |next| next.start);
            if until <= word.start {
                until = word.start + 0.2;
            }
            let color = colors.next().map_or(WHITE, String::as_str);
            let texts: Vec<String> = phrase
                .iter()
                .enumerate()
                .map(|(index, word)| {
                    let text = shown(&word.text);
                    if index != spoken {
                        return text;
                    }
                    format!(
                        "{{\\c{color}\\3c{BLACK}\\blur2\\fscx110\\fscy110}}{text}\
                         {{\\c{WHITE}\\3c{BLACK}\\fscx100\\fscy100\\blur1}}"
                    )
                })
                .collect();
            let lines: Vec<String> =
                texts.chunks(WORDS_PER_LINE).map(|line| line.join(" ")).collect();
            out.push_str(&format!(
                "Dialogue: 0,{},{},Default,,0,0,0,,{{\\fn{font}\\blur1\\c{WHITE}\\3c{BLACK}}}{}\n",
                time(word.start),
                time(until),
                lines.join("\\N")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made with the Python version of this project, from the same words.
    #[test]
    fn subtitles_are_the_same_as_in_the_old_version() {
        let data: Value = serde_json::from_str(include_str!("../tests/data/whisper.json")).unwrap();
        let expected = include_str!("../tests/data/subtitles.ass").replace("\r\n", "\n");
        let words = from_whisper(&data).words;
        assert_eq!(subtitles(&words, 3.0, 20.0, &Look::default()), expected);
    }

    #[test]
    fn a_transcript_without_word_times_still_gives_words() {
        let data = serde_json::json!({
            "segments": [{"start": 1.0, "end": 3.0, "text": " one two three four"}]
        });
        let transcript = from_whisper(&data);
        assert_eq!(transcript.words.len(), 4);
        assert_eq!(transcript.words[1].start, 1.5);
        assert_eq!(transcript.lines.len(), 1);
    }

    #[test]
    fn silence_gives_no_subtitles() {
        assert_eq!(subtitles(&[], 0.0, 60.0, &Look::default()), "");
    }

    #[test]
    fn spoken_text_cannot_smuggle_in_subtitle_commands() {
        assert_eq!(shown("{\\fs200}hey"), "FS200HEY");
    }
}
