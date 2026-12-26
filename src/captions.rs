//! What is said in a video, and when: the words that Whisper heard.

use serde_json::Value;

use crate::hindi::to_roman;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whisper_gives_every_word_with_its_time() {
        let data: Value = serde_json::from_str(include_str!("../tests/data/whisper.json")).unwrap();
        let transcript = from_whisper(&data);
        assert_eq!(transcript.words.len(), data["words"].as_array().unwrap().len());
        assert!(transcript.words.iter().all(|word| word.end > word.start));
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
}
