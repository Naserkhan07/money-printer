//! Finds the parts of a video that work as shorts. The AI judges the words; how loud it suddenly
//! gets and what other viewers watched again tell what the words alone do not.

use serde_json::Value;

use crate::captions::{Line, Transcript};
use crate::tools::{say, shorten, text_at};

pub const SHORTEST: f64 = 20.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    pub start: f64,
    pub seconds: f64,
}

impl Moment {
    fn end(&self) -> f64 {
        self.start + self.seconds
    }

    fn overlaps(&self, start: f64, end: f64) -> bool {
        self.start < end && start < self.end()
    }
}

/// A part of the video that stands out, and how much (0 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peak {
    pub start: f64,
    pub end: f64,
    pub strength: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Signals {
    loud: Vec<Peak>,
    replayed: Vec<Peak>,
}

impl Signals {
    /// `decibels` is how loud each second is, and `heatmap` YouTube's graph "most replayed", which
    /// only videos with many views have.
    pub fn new(decibels: &[f64], heatmap: &[Peak]) -> Self {
        Self { loud: loud(decibels), replayed: replayed(heatmap) }
    }

    fn strongest(peaks: &[Peak], moment: Moment) -> f64 {
        peaks
            .iter()
            .filter(|peak| moment.overlaps(peak.start, peak.end))
            .map(|peak| peak.strength)
            .fold(0.0, f64::max)
    }

    /// Points on top of those of the AI.
    fn bonus(&self, moment: Moment) -> f64 {
        8.0 * Self::strongest(&self.loud, moment) + 12.0 * Self::strongest(&self.replayed, moment)
    }

    fn marks(&self, line: &Line) -> &'static str {
        let here = |peaks: &[Peak]| {
            peaks.iter().any(|peak| peak.start < line.end && line.start < peak.end)
        };
        match (here(&self.loud), here(&self.replayed)) {
            (true, true) => " [LOUD] [REPLAYED]",
            (true, false) => " [LOUD]",
            (false, true) => " [REPLAYED]",
            (false, false) => "",
        }
    }
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted.get(sorted.len() / 2).copied().unwrap_or(0.0)
}

/// Shouts, laughter, action: seconds that are much louder than the minute around them. Some
/// channels are quiet and others shout all the time, so a video is only compared with itself.
fn loud(decibels: &[f64]) -> Vec<Peak> {
    const LOUDER: f64 = 3.5;
    let last = decibels.len();
    let over: Vec<f64> = (0..last)
        .map(|at| decibels[at] - median(&decibels[at.saturating_sub(30)..(at + 31).min(last)]))
        .collect();
    let mut found: Vec<usize> = (0..last)
        .filter(|at| {
            let around = &over[at.saturating_sub(10)..(at + 11).min(last)];
            over[*at] >= LOUDER && around.iter().all(|other| *other <= over[*at])
        })
        .collect();
    found.sort_by(|a, b| over[*b].total_cmp(&over[*a]));
    found.truncate((last / 120).clamp(4, 30));
    let most = found.first().map_or(1.0, |at| over[*at]);
    found
        .into_iter()
        .map(|at| Peak { start: at as f64, end: at as f64 + 1.0, strength: over[at] / most })
        .collect()
}

/// The start is always watched most, because everybody begins there. That says nothing.
fn replayed(heatmap: &[Peak]) -> Vec<Peak> {
    let total = heatmap.last().map_or(0.0, |part| part.end);
    let rest: Vec<Peak> =
        heatmap.iter().filter(|part| part.start >= total * 0.05).copied().collect();
    let usual = median(&rest.iter().map(|part| part.strength).collect::<Vec<_>>());
    let most = rest.iter().map(|part| part.strength).fold(0.0, f64::max);
    if most - usual < 0.1 {
        return vec![];
    }
    rest.into_iter()
        .map(|part| Peak { strength: (part.strength - usual) / (most - usual), ..part })
        .filter(|part| part.strength >= 0.5)
        .collect()
}

/// The transcript as the AI reads it: every line with its time, and marks where something stands
/// out, also where nobody speaks.
pub fn marked_lines(transcript: &Transcript, signals: &Signals) -> Vec<String> {
    let mut lines: Vec<(f64, String)> = transcript
        .lines
        .iter()
        .map(|line| {
            let marks = signals.marks(line);
            (line.start, format!("[{:.1}-{:.1}] {}{marks}", line.start, line.end, line.text))
        })
        .collect();
    for peak in &signals.loud {
        let spoken = |line: &Line| peak.start < line.end && line.start < peak.end;
        if !transcript.lines.iter().any(spoken) {
            let text = format!("[{:.1}-{:.1}] (no words) [LOUD]", peak.start, peak.end);
            lines.push((peak.start, text));
        }
    }
    lines.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    lines.into_iter().map(|(_, line)| line).collect()
}

/// The sentences by the time of their words. Whisper's own lines often begin in the middle of one.
fn sentences(transcript: &Transcript) -> Vec<Line> {
    let mut found: Vec<Line> = Vec::new();
    let mut open = false;
    for word in &transcript.words {
        match found.last_mut().filter(|last| open && word.start - last.end < 1.0) {
            Some(last) => {
                last.text = format!("{} {}", last.text, word.text);
                last.end = word.end.max(last.end);
            }
            None => {
                found.push(Line { text: word.text.clone(), start: word.start, end: word.end });
            }
        }
        open = !word
            .text
            .trim_end_matches(['"', '\'', '”', '’', '»', ')'])
            .ends_with(['.', '?', '!', '…', '।']);
    }
    if found.is_empty() { transcript.lines.clone() } else { found }
}

/// Moves the borders of a moment to where a sentence starts and ends. When something loud happens
/// at its end or soon after, that is what the clip was leading up to, so it goes on until the
/// reaction to it.
fn fit(
    sentences: &[Line],
    loud: &[Peak],
    start: f64,
    end: f64,
    total: f64,
    longest: f64,
) -> Moment {
    const REACTION: f64 = 4.0;
    let shortest = SHORTEST.min(longest);
    // Rather a little earlier than later: the first words must not be missing.
    let far = |line: &Line| {
        let later = line.start - start;
        if later > 0.0 { later * 2.0 } else { -later }
    };
    let first = (0..sentences.len())
        .min_by(|a, b| far(&sentences[*a]).total_cmp(&far(&sentences[*b])))
        .filter(|index| far(&sentences[*index]) <= 8.0);
    let begin = first.map_or(start, |index| {
        // A little air, but nothing of the sentence before.
        let before = if index > 0 { sentences[index - 1].end } else { 0.0 };
        let start = sentences[index].start;
        (start - 0.2).max(before.min(start))
    });
    let mut end = end.clamp(begin + shortest, begin + longest);
    let payoff = loud
        .iter()
        .filter(|peak| peak.strength >= 0.6)
        .filter(|peak| (end - 3.0..end + 15.0).contains(&peak.start))
        .map(|peak| peak.end + REACTION)
        .filter(|after| *after <= begin + longest)
        .fold(end, f64::max);
    let extended = payoff > end;
    end = payoff;
    let stop = sentences
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            let fits = (begin + shortest..=begin + longest).contains(&line.end);
            fits && (line.end - end).abs() <= 8.0 && !(extended && line.end < end - REACTION)
        })
        .min_by(|(_, a), (_, b)| (a.end - end).abs().total_cmp(&(b.end - end).abs()));
    let end = stop.map_or(end, |(index, line)| {
        let next = sentences.get(index + 1).map_or(total, |next| next.start.max(line.end));
        (line.end + 0.4).min(next)
    });
    let seconds = (end - begin).clamp(shortest, longest).min(total);
    Moment { start: begin.min(total - seconds).max(0.0), seconds }
}

/// The best moments out of the answer of the AI, the strongest first, because that is the order in
/// which they are posted.
pub fn best(
    answer: &Value,
    transcript: &Transcript,
    signals: &Signals,
    total: f64,
    count: usize,
    longest: f64,
) -> Vec<Moment> {
    let number = |value: &Value| match value {
        Value::String(text) => text.trim().parse().ok(),
        other => other.as_f64(),
    };
    let sentences = sentences(transcript);
    let mut found: Vec<(f64, Moment, String)> = Vec::new();
    for clip in answer["clips"].as_array().into_iter().flatten() {
        let Some(start) = number(&clip["start_seconds"]).filter(|s| (0.0..total).contains(s))
        else {
            continue;
        };
        let end = number(&clip["end_seconds"]).unwrap_or(start + longest);
        let moment = fit(&sentences, &signals.loud, start, end, total, longest);
        let points = number(&clip["score"]).unwrap_or(50.0).clamp(0.0, 100.0);
        // The start of a video mostly shows pieces of what comes later, without how they end.
        let start = if moment.start < 45.0 { -12.0 } else { 0.0 };
        found.push((points + signals.bonus(moment) + start, moment, text_at(clip, "reason")));
    }
    // Among equals the order of the AI stays.
    found.sort_by(|(a, ..), (b, ..)| b.total_cmp(a));
    let mut chosen: Vec<Moment> = Vec::new();
    for (points, moment, reason) in found {
        if chosen.len() == count || chosen.iter().any(|c| c.overlaps(moment.start, moment.end())) {
            continue;
        }
        chosen.push(moment);
        say(format!(
            "  {}. at {:.0}:{:02.0}, {:.0} seconds, {points:.0} points: {}",
            chosen.len(),
            (moment.start / 60.0).floor(),
            (moment.start % 60.0).floor(),
            moment.seconds,
            shorten(&reason, 140)
        ));
    }
    chosen
}

/// Without an AI: around what stands out most, and else spread over the video.
pub fn without_ai(
    transcript: &Transcript,
    signals: &Signals,
    total: f64,
    count: usize,
    longest: f64,
) -> Vec<Moment> {
    let mut peaks: Vec<Peak> = signals.replayed.iter().chain(&signals.loud).copied().collect();
    peaks.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    let sentences = sentences(transcript);
    let mut chosen: Vec<Moment> = Vec::new();
    for peak in peaks {
        let start = (peak.start - 12.0).max(0.0);
        let moment = fit(&sentences, &signals.loud, start, peak.end + 18.0, total, longest);
        if chosen.len() < count && !chosen.iter().any(|c| c.overlaps(moment.start, moment.end())) {
            chosen.push(moment);
        }
    }
    if chosen.len() < count { evenly(total, count, longest) } else { chosen }
}

/// Moments at equal distances.
fn evenly(total: f64, count: usize, seconds: f64) -> Vec<Moment> {
    let seconds = seconds.min(total);
    let gap = ((total - count as f64 * seconds) / (count + 1) as f64).max(0.0);
    (0..count)
        .map(|index| Moment { start: gap + index as f64 * (seconds + gap), seconds })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::captions::Word;

    /// A sentence of ten seconds after the other: ten words, in two lines of five seconds.
    fn talk() -> Transcript {
        let words: Vec<Word> = (0..600)
            .map(|index| {
                let start = f64::from(index) + 0.5;
                let text = if index % 10 == 9 { "over!" } else { "word" };
                Word { text: text.into(), start, end: start + 0.8 }
            })
            .collect();
        let lines = words
            .chunks(5)
            .map(|some| Line {
                text: some.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" "),
                start: some[0].start,
                end: some[4].end,
            })
            .collect();
        Transcript { words, lines }
    }

    #[test]
    fn a_shout_stands_out_and_a_video_that_is_always_loud_does_not() {
        let mut sound = vec![-24.0; 600];
        assert_eq!(loud(&sound), vec![]);
        // Louder and louder, but slowly.
        sound.iter_mut().enumerate().for_each(|(at, level)| *level += at as f64 / 100.0);
        assert_eq!(loud(&sound), vec![]);
        sound[200] += 10.0;
        sound[203] += 6.0;
        sound[400] += 5.0;
        let found = loud(&sound);
        assert_eq!(found.iter().map(|peak| peak.start).collect::<Vec<_>>(), [200.0, 400.0]);
        assert_eq!(found[0].strength, 1.0);
        assert!((0.4..0.6).contains(&found[1].strength));
        assert_eq!(loud(&[]), vec![]);
    }

    #[test]
    fn the_start_of_a_video_is_not_a_highlight_because_everybody_begins_there() {
        let graph: Vec<Peak> = (0..100)
            .map(|index| {
                let strength = match index {
                    0..=3 => 1.0,
                    70 => 0.8,
                    _ => 0.3,
                };
                let start = f64::from(index) * 10.0;
                Peak { start, end: start + 10.0, strength }
            })
            .collect();
        let found = replayed(&graph);
        assert_eq!(found, [Peak { start: 700.0, end: 710.0, strength: 1.0 }]);
        assert_eq!(replayed(&graph[10..60]), vec![], "a flat graph says nothing");
        assert_eq!(replayed(&[]), vec![]);
    }

    #[test]
    fn a_short_begins_and_ends_with_a_sentence() {
        let lines = sentences(&talk());
        assert_eq!(lines.len(), 60);
        // From the middle of a sentence to the middle of another one.
        let moment = fit(&lines, &[], 105.5, 134.0, 600.0, 60.0);
        assert!((100.2..=100.5).contains(&moment.start), "{moment:?}");
        assert!((130.3..=130.5).contains(&moment.end()), "{moment:?}");
        for (start, end) in [(0.0, 5.0), (300.0, 500.0), (590.0, 600.0), (50.0, 40.0)] {
            let moment = fit(&lines, &[], start, end, 600.0, 60.0);
            assert!((SHORTEST..=60.0).contains(&moment.seconds), "{moment:?}");
            assert!(moment.start >= 0.0 && moment.end() <= 600.0, "{moment:?}");
        }
        let anywhere = fit(&[], &[], 30.0, 70.0, 600.0, 60.0);
        assert_eq!(anywhere, Moment { start: 30.0, seconds: 40.0 });
    }

    #[test]
    fn a_short_does_not_stop_right_before_the_bang() {
        let bang = |start: f64, strength: f64| [Peak { start, end: start + 1.0, strength }];
        let lines = sentences(&talk());
        let end = |loud: &[Peak]| fit(&lines, loud, 100.5, 130.3, 600.0, 60.0).end().floor();
        assert_eq!(end(&[]), 130.0);
        assert_eq!(end(&bang(142.0, 1.0)), 150.0);
        assert_eq!(end(&bang(142.0, 0.3)), 130.0, "not for every noise");
        assert_eq!(end(&bang(148.0, 1.0)), 130.0, "too far away");
        // Nobody says a word after it, but the reaction can be seen.
        let silent = &lines[..13];
        let moment = fit(silent, &bang(140.0, 1.0), 100.5, 130.3, 600.0, 60.0);
        assert!((144.9..=145.1).contains(&moment.end()), "{moment:?}");
    }

    #[test]
    fn the_strongest_moment_comes_first_and_none_twice() {
        let answer = json!({ "clips": [
            { "start_seconds": 100.5, "end_seconds": 130.3, "score": 70, "reason": "a" },
            { "start_seconds": "300.5", "end_seconds": 340.3, "score": "90", "reason": "b" },
            { "start_seconds": 310.5, "end_seconds": 350.3, "score": 89, "reason": "b again" },
            { "start_seconds": 400.5, "end_seconds": 430.3, "score": 68, "reason": "a shout" },
            { "start_seconds": 200.5, "end_seconds": 230.3, "score": 10, "reason": "weak" },
            { "start_seconds": 9999, "score": 100 }, { "score": 100 }
        ]});
        let shout = Peak { start: 410.0, end: 411.0, strength: 1.0 };
        let signals = Signals { loud: vec![shout], replayed: vec![] };
        let starts = |count| -> Vec<f64> {
            best(&answer, &talk(), &signals, 600.0, count, 60.0)
                .iter()
                .map(|moment| moment.start.round())
                .collect()
        };
        assert_eq!(starts(3), [300.0, 400.0, 100.0]);
        assert_eq!(starts(9).len(), 4);
        assert!(best(&json!({}), &talk(), &signals, 600.0, 4, 60.0).is_empty());
    }

    #[test]
    fn without_an_ai_the_shorts_are_where_something_happens() {
        let peak = |start: f64| Peak { start, end: start + 1.0, strength: 1.0 };
        let signals = Signals { loud: vec![peak(150.0), peak(450.0)], replayed: vec![] };
        let chosen = without_ai(&talk(), &signals, 600.0, 2, 60.0);
        assert!(chosen[0].overlaps(150.0, 151.0) && chosen[1].overlaps(450.0, 451.0));
        assert_eq!(without_ai(&talk(), &signals, 600.0, 3, 60.0), evenly(600.0, 3, 60.0));
    }

    #[test]
    fn the_ai_sees_where_it_gets_loud_and_what_was_replayed() {
        let peak = |start: f64| vec![Peak { start, end: start + 1.0, strength: 1.0 }];
        let signals = Signals { loud: peak(1.0), replayed: peak(7.0) };
        let lines = marked_lines(&talk(), &signals);
        assert_eq!(lines[0], "[0.5-5.3] word word word word word [LOUD]");
        assert_eq!(lines[1], "[5.5-10.3] word word word word over! [REPLAYED]");
        assert_eq!(lines[2], "[10.5-15.3] word word word word word");
        let mut talk = talk();
        talk.lines.truncate(1);
        let signals = Signals { loud: peak(9.0), replayed: vec![] };
        assert_eq!(marked_lines(&talk, &signals)[1], "[9.0-10.0] (no words) [LOUD]");
    }

    #[test]
    fn without_any_ai_the_shorts_are_spread_over_the_video() {
        let chosen = evenly(600.0, 4, 60.0);
        assert_eq!(chosen.len(), 4);
        assert!(chosen.windows(2).all(|pair| !pair[0].overlaps(pair[1].start, pair[1].end())));
        assert!(chosen[3].start + 60.0 <= 600.0);
        assert_eq!(evenly(40.0, 1, 60.0), [Moment { start: 0.0, seconds: 40.0 }]);
    }
}
