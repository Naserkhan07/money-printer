//! The subtitles burned into every short. A phrase of one or two lines pops in, settles and then
//! keeps growing slowly. Each word fades in when it is spoken, and glows in its own color.
//!
//! They are written in the ASS format, which FFmpeg draws.

use crate::captions::Word;
use crate::config::{Color, Look};

/// The font is part of the program, so the shorts look the same on every computer.
/// It is League Spartan (see assets/fonts/OFL.txt) in one weight, with lines closer together.
pub const FONT: &[u8] = include_bytes!("../assets/fonts/LeagueSpartanShorts.ttf");
const FONT_NAME: &str = "League Spartan Shorts";
/// Height of a line in the units of the font, and how wide A to Z and 0 to 9 are.
const FONT_LINE: f64 = 1882.0;
const LETTERS: [u16; 26] = [
    1357, 1120, 1290, 1203, 1070, 962, 1471, 1279, 544, 822, 1163, 983, 1650, 1449, 1486, 1109,
    1462, 1186, 1122, 1021, 1274, 1353, 1837, 1419, 1204, 1264,
];
const DIGITS: [u16; 10] = [1187, 657, 1141, 1077, 1055, 1081, 1126, 1092, 1123, 1126];
const SPACING: f64 = 5.0;
/// The letters are drawn a little wider than the font has them.
const WIDER: f64 = 1.02;

/// The middle of the text: in the see-through area right under the video, not over faces, and
/// above the buttons and titles of the apps.
const MIDDLE: (u32, u32) = (540, 1400);
const WIDEST_LINE: f64 = 880.0;
const LINES: usize = 2;
const LONGEST_GAP: f64 = 0.6;

/// Words appear slightly before they are heard, which feels exact.
const EARLY: f64 = 0.05;
const FADE: u32 = 130;
/// How a phrase comes in: the size in percent at each of these milliseconds.
const POP: [(u32, f64); 4] = [(0, 72.0), (100, 104.0), (200, 89.0), (330, 100.0)];
/// After that it grows by this many percent each second, for this many milliseconds at most.
const GROWTH: f64 = 5.0;
const GROWS_FOR: u32 = 2400;
const SLANT: &str = "-0.2";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ink {
    Full(Color),
    /// Only the edge of the letters, in white.
    Hollow,
}

/// How one line of a phrase looks. When `accent` is set, its most important word stands out.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Style {
    ink: Ink,
    accent: Option<Color>,
    slanted: bool,
}

/// Words that are on screen together, line by line.
#[derive(Debug, PartialEq)]
struct Phrase {
    lines: Vec<Vec<Word>>,
}

impl Phrase {
    fn words(&self) -> impl Iterator<Item = &Word> {
        self.lines.iter().flatten()
    }

    fn start(&self) -> f64 {
        (self.lines[0][0].start - EARLY).max(0.0)
    }

    fn end(&self) -> f64 {
        self.words().last().map_or(0.0, |word| word.end)
    }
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
        .filter(|word| word.end > word.start && !shown(&word.text).is_empty())
        .collect()
}

/// The text as it is drawn. `{`, `}` and `\` are commands in this subtitle format, so they may not
/// come from a transcript. Commas and full stops are left out.
fn shown(text: &str) -> String {
    let text = text.replace(['{', '}', '\\'], "").to_uppercase();
    text.trim().trim_end_matches([',', '.', ';', ':']).to_string()
}

/// How wide the text is on screen.
fn width(text: &str, size: f64) -> f64 {
    let units: f64 = text
        .chars()
        .map(|letter| match letter {
            'A'..='Z' => f64::from(LETTERS[letter as usize - 'A' as usize]),
            '0'..='9' => f64::from(DIGITS[letter as usize - '0' as usize]),
            ' ' | '\'' | '’' | '!' | '.' | ',' => 550.0,
            _ => 1200.0,
        })
        .sum();
    (units * size / FONT_LINE + text.chars().count() as f64 * SPACING) * WIDER
}

fn line_width(words: &[Word], size: f64) -> f64 {
    let texts: Vec<String> = words.iter().map(|word| shown(&word.text)).collect();
    width(&texts.join(" "), size)
}

/// Shares words out between lines, so that the widest line is as narrow as possible.
/// `None` when they do not fit on the screen together.
fn arrange(words: &[Word], size: f64) -> Option<Vec<Vec<Word>>> {
    if words.len() == 1 || line_width(words, size) <= WIDEST_LINE {
        return Some(vec![words.to_vec()]);
    }
    const { assert!(LINES == 2) };
    (1..words.len())
        .map(|at| words.split_at(at))
        .map(|(first, second)| {
            (line_width(first, size).max(line_width(second, size)), first, second)
        })
        .filter(|(widest, ..)| *widest <= WIDEST_LINE)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, first, second)| vec![first.to_vec(), second.to_vec()])
}

/// Groups words into phrases. A phrase ends with a sentence, with a pause, or when it is full.
fn phrases(words: &[Word], size: f64) -> Vec<Phrase> {
    let mut groups: Vec<Vec<Word>> = Vec::new();
    for word in words {
        if let Some(group) = groups.last_mut() {
            let last = &group[group.len() - 1];
            let ended =
                last.text.trim_end_matches(['"', '\'', '”', '’']).ends_with(['.', '?', '!', '।']);
            if !ended && word.start - last.end < LONGEST_GAP {
                group.push(word.clone());
                if arrange(group, size).is_some() {
                    continue;
                }
                group.pop();
            }
        }
        groups.push(vec![word.clone()]);
    }
    groups
        .iter()
        .map(|group| Phrase { lines: arrange(group, size).unwrap_or_else(|| vec![group.clone()]) })
        .collect()
}

/// The word that stands out in a line: the longest one.
fn important(line: &[Word]) -> usize {
    let letters = |word: &Word| shown(&word.text).chars().filter(|c| c.is_alphanumeric()).count();
    (0..line.len()).max_by_key(|index| (letters(&line[*index]), *index)).unwrap_or(0)
}

/// Different looks take turns, so that no two phrases in a row look the same.
fn styles(phrase: &Phrase, number: usize, colors: &[Color]) -> Vec<Style> {
    let color = |step: usize| colors.get((number + step) % colors.len().max(1)).copied();
    let main = color(0).unwrap_or(Color::WHITE);
    let other = color(1).unwrap_or(Color::WHITE);
    let plain = Style { ink: Ink::Full(Color::WHITE), accent: Some(main), slanted: false };
    let all = |color| Style { ink: Ink::Full(color), accent: None, slanted: false };
    let hollow = Style { ink: Ink::Hollow, accent: None, slanted: false };

    if phrase.lines.len() > 1 {
        return match number % 4 {
            0 | 2 => vec![plain, all(other)],
            1 => vec![all(main), Style { slanted: true, ..all(other) }],
            _ => vec![all(main), hollow],
        };
    }
    let line = &phrase.lines[0];
    let last = shown(&line[line.len() - 1].text);
    vec![if last.ends_with('!') {
        Style { slanted: true, ..all(main) }
    } else if last.ends_with('?') || line.len() <= 2 {
        all(main)
    } else {
        match number % 6 {
            3 => Style { slanted: true, ..plain },
            5 => Style { slanted: true, ..hollow },
            _ => plain,
        }
    }]
}

/// Every phrase is drawn three times: a wide dark shadow, a glow, and the letters on top.
#[derive(Debug, Clone, Copy)]
enum Layer {
    Shadow,
    Glow,
    Letters,
}

impl Layer {
    /// The commands for a word that becomes visible between two times.
    fn commands(self, ink: Ink, from: u32, until: u32) -> String {
        let color = match ink {
            Ink::Full(color) => color,
            Ink::Hollow => Color::WHITE,
        };
        let look = |fill: Color, edge: Color, border: &str, blur: &str| {
            format!("\\1c{}\\3c{}\\bord{border}\\blur{blur}\\alpha&HFF&", fill.ass(), edge.ass())
        };
        match (self, ink) {
            (Layer::Shadow, _) => {
                let shade =
                    if color == Color::WHITE { Color::BLACK } else { color.mix(Color::BLACK, 0.7) };
                format!("{}\\t({from},{until},\\alpha&H48&)", look(shade, shade, "17", "22"))
            }
            // Takes up its place, but cannot be seen.
            (Layer::Glow, Ink::Hollow) => "\\alpha&HFF&".into(),
            (Layer::Glow, _) => {
                format!("{}\\t({from},{until},\\alpha&HA8&)", look(color, color, "1.5", "9"))
            }
            (Layer::Letters, Ink::Hollow) => {
                format!("{}\\t({from},{until},\\3a&H00&)", look(color, color, "2.1", "0.5"))
            }
            (Layer::Letters, _) => {
                let edge = color.mix(Color::WHITE, 0.55);
                format!("{}\\t({from},{until},\\alpha&H00&)", look(color, edge, "1.3", "0.5"))
            }
        }
    }
}

fn time(seconds: f64) -> String {
    let hundredths = (seconds.max(0.0) * 100.0).round_ties_even() as u64;
    let (seconds, hundredths) = (hundredths / 100, hundredths % 100);
    format!("{}:{:02}:{:02}.{hundredths:02}", seconds / 3600, seconds % 3600 / 60, seconds % 60)
}

/// The size of a phrase over time. `fit` makes a very long word smaller.
fn movement(shown_for: u32, fit: f64) -> String {
    let scale =
        |percent: f64| format!("\\fscx{:.1}\\fscy{:.1}", percent * fit * WIDER, percent * fit);
    let mut commands = scale(POP[0].1);
    for pair in POP.windows(2) {
        commands.push_str(&format!("\\t({},{},{})", pair[0].0, pair[1].0, scale(pair[1].1)));
    }
    let (settled, percent) = POP[POP.len() - 1];
    let grows_for = shown_for.saturating_sub(settled).min(GROWS_FOR);
    if grows_for > 0 {
        let end = percent + GROWTH * f64::from(grows_for) / 1000.0;
        commands.push_str(&format!("\\t({settled},{},{})", settled + grows_for, scale(end)));
    }
    commands
}

/// The subtitle file (ASS) for one short. Empty when nothing is said.
pub fn subtitles(words: &[Word], start: f64, seconds: f64, look: &Look) -> String {
    let words = cut(words, start, seconds);
    if words.is_empty() {
        return String::new();
    }
    let size = f64::from(look.font_size);
    let mut out = format!(
        "[Script Info]\n\
         ScriptType: v4.00+\n\
         PlayResX: 1080\n\
         PlayResY: 1920\n\
         WrapStyle: 2\n\
         ScaledBorderAndShadow: yes\n\
         \n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, \
         BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, \
         BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,{FONT_NAME},{size},&H00FFFFFF,&H00FFFFFF,&H00000000,&H00000000,0,0,0,0,\
         100,100,{SPACING},0,1,0,0,5,0,0,0,1\n\
         \n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    );

    let phrases = phrases(&words, size);
    for (number, phrase) in phrases.iter().enumerate() {
        let from = phrase.start();
        // Stays until the next phrase when that comes soon, so the text does not flicker.
        let end = match phrases.get(number + 1).map(Phrase::start) {
            Some(next) if next - phrase.end() < LONGEST_GAP => next,
            _ => phrase.end() + 0.3,
        };
        let end = end.max(from + 0.35).min(seconds);
        let gone = (end + f64::from(FADE) / 1000.0).min(seconds);
        let widest = phrase.lines.iter().map(|line| line_width(line, size)).fold(0.0, f64::max);
        let movement = movement(((end - from) * 1000.0) as u32, (WIDEST_LINE / widest).min(1.0));
        let styles = styles(phrase, number, &look.colors);

        for (depth, layer) in [Layer::Shadow, Layer::Glow, Layer::Letters].into_iter().enumerate() {
            let lines: Vec<String> = phrase
                .lines
                .iter()
                .zip(&styles)
                .map(|(line, style)| {
                    let stands_out = important(line);
                    let words: Vec<String> = line
                        .iter()
                        .enumerate()
                        .map(|(index, word)| {
                            let ink = match style.accent {
                                Some(color) if index == stands_out => Ink::Full(color),
                                _ => style.ink,
                            };
                            let at = ((word.start - EARLY - from).max(0.0) * 1000.0) as u32;
                            let slant = if style.slanted { SLANT } else { "0" };
                            let commands = layer.commands(ink, at, at + FADE);
                            format!("{{\\fax{slant}{commands}}}{}", shown(&word.text))
                        })
                        .collect();
                    words.join(" ")
                })
                .collect();
            out.push_str(&format!(
                "Dialogue: {},{},{},Default,,0,0,0,,{{\\pos({},{})\\fad(0,{FADE}){movement}}}{}\n",
                number * 3 + depth,
                time(from),
                time(gone),
                MIDDLE.0,
                MIDDLE.1,
                lines.join("\\N")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::captions::{from_whisper, spread};

    const SIZE: f64 = 65.0;

    fn lines(phrase: &Phrase) -> Vec<String> {
        let text = |line: &Vec<Word>| {
            line.iter().map(|word| shown(&word.text)).collect::<Vec<_>>().join(" ")
        };
        phrase.lines.iter().map(text).collect()
    }

    /// The file is also what the test of the finished short draws. When the look is changed on
    /// purpose: `NEW_SUBTITLES=1 cargo test subtitles`, then look at the difference.
    #[test]
    fn the_subtitle_file_is_as_expected() {
        let data = serde_json::from_str(include_str!("../tests/data/whisper.json")).unwrap();
        let made = subtitles(&from_whisper(&data).words, 3.0, 20.0, &Look::default());
        if std::env::var_os("NEW_SUBTITLES").is_some() {
            std::fs::write("tests/data/subtitles.ass", &made).unwrap();
            return;
        }
        assert_eq!(made, include_str!("../tests/data/subtitles.ass").replace("\r\n", "\n"));
    }

    #[test]
    fn phrases_end_with_the_sentence_and_lines_are_balanced() {
        let mut words = spread("Your girlfriend is watching you.", 0.0, 1.0);
        words.extend(spread("Who? What girlfriend is watching me?", 1.0, 3.0));
        words.extend(spread("After a long pause", 9.0, 10.0));
        let all: Vec<Vec<String>> = phrases(&words, SIZE).iter().map(lines).collect();
        assert_eq!(
            all,
            [
                vec!["YOUR GIRLFRIEND", "IS WATCHING YOU"],
                vec!["WHO?"],
                vec!["WHAT GIRLFRIEND", "IS WATCHING ME?"],
                vec!["AFTER A LONG PAUSE"],
            ]
        );
    }

    #[test]
    fn nothing_is_wider_than_the_screen() {
        let talk = "Wow WWWWWWWW MMMMMMMM WWWWWWW and Donaudampfschifffahrtselektrizitaeten \
                    then many more words without any end or pause so that lines are really full";
        let words = spread(talk, 0.0, 12.0);
        let phrases = phrases(&words, SIZE);
        assert_eq!(phrases.iter().map(|phrase| phrase.words().count()).sum::<usize>(), words.len());
        for phrase in &phrases {
            assert!(phrase.lines.len() <= LINES);
            for line in &phrase.lines {
                assert!(line.len() == 1 || line_width(line, SIZE) <= WIDEST_LINE);
            }
        }
        // The very long word is drawn smaller.
        let made = subtitles(&words, 0.0, 12.0, &Look::default());
        assert!(
            made.lines().any(|line| line.contains("DONAU") && line.contains("\\fscx5")),
            "{made}"
        );
    }

    #[test]
    fn a_word_fades_in_when_it_is_spoken() {
        let words = spread("one two three four", 1.0, 3.0);
        let made = subtitles(&words, 0.0, 10.0, &Look::default());
        let letters = made.lines().last().unwrap();
        assert!(letters.starts_with("Dialogue: 2,0:00:00.95,0:00:03.43,"), "{letters}");
        for time in ["\\t(0,130,", "\\t(500,630,", "\\t(1000,1130,", "\\t(1500,1630,"] {
            assert!(letters.contains(time), "{time} in {letters}");
        }
    }

    #[test]
    fn silence_gives_no_subtitles() {
        assert_eq!(subtitles(&[], 0.0, 60.0, &Look::default()), "");
    }

    #[test]
    fn spoken_text_cannot_smuggle_in_subtitle_commands() {
        assert_eq!(shown("{\\fs200}hey"), "FS200HEY");
    }

    #[test]
    fn colors_are_mixed_and_written_the_way_subtitles_want_them() {
        assert_eq!(Color(0xFF2EFF).ass(), "&HFF2EFF&");
        assert_eq!(Color(0x102030).ass(), "&H302010&");
        assert_eq!(Color::BLACK.mix(Color::WHITE, 0.5), Color(0x808080));
        assert!(Color::try_from("red".to_string()).is_err());
    }
}
