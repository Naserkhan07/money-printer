//! Draws the thumbnail of a short: its best picture, large, in the see-through design.

use std::fs;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::config::{Thumbnail, Tools};
use crate::hindi::to_roman;
use crate::media::{Cut, FONTS, good};
use crate::tools::run;

/// Pictures looked at for each second of a short.
const PER_SECOND: usize = 4;
/// So many of them are shown to the AI.
pub const CHOICE: usize = 9;
/// The size at which the AI sees one picture, and the gap between two.
const SHOWN: (f64, f64) = (426.0, 240.0);
const GAP: f64 = 6.0;
/// So much of the height of the picture belongs to the words.
const WORDS: f64 = 0.4;
const WIDTH: usize = 160;
const HEIGHT: usize = 90;

/// What the AI wants on the thumbnail.
#[derive(Debug, Clone, PartialEq)]
pub struct Cover {
    /// Which of the pictures, from 0.
    pub picture: usize,
    /// Where the most important thing in it is: 0 is the left edge and 1 the right one.
    pub center: f64,
    /// The words go to the top, because that thing is at the bottom.
    pub top: bool,
    pub text: String,
}

impl Cover {
    /// `area` is what must stay visible, as the AI saw it: top, left, bottom and right in
    /// thousandths of the whole image with the nine pictures.
    pub fn new(picture: usize, area: Option<[f64; 4]>, text: String) -> Self {
        let middle = Self { picture, center: 0.5, top: false, text };
        let Some([top, left, bottom, right]) = area else {
            return middle;
        };
        // Three pictures and the two gaps between them.
        let place = |at: f64, index: usize, size: f64| {
            (at / 1000.0 * (3.0 * size + 2.0 * GAP) - index as f64 * (size + GAP)) / size
        };
        let center = place((left + right) / 2.0, picture % 3, SHOWN.0);
        let top = place(top, picture / 3, SHOWN.1);
        let bottom = place(bottom, picture / 3, SHOWN.1);
        // An area in another picture says nothing about this one.
        let inside = 0.0..=1.0;
        if !inside.contains(&center) || !inside.contains(&((top + bottom) / 2.0)) {
            return middle;
        }
        // The upper end is the head of a person, so the words only go up when it is far below.
        Self { center, top: top > WORDS && bottom > 1.0 - WORDS, ..middle }
    }
}

/// Makes the thumbnail for one short. `choose` is shown nine pictures in one image.
pub fn make(
    tools: &Tools,
    look: Thumbnail,
    cut: &Cut,
    choose: impl FnOnce(&[u8]) -> Option<Cover>,
) -> Result<()> {
    let small = cut.folder.join("pictures.gray");
    let filter = format!("fps={PER_SECOND},scale={WIDTH}:{HEIGHT},format=gray");
    draw(tools, cut, &["-vf", &filter, "-f", "rawvideo", "pictures.gray"])?;
    let pictures = fs::read(&small)?;
    fs::remove_file(small)?;
    let sharp: Vec<f64> = pictures
        .as_chunks::<{ WIDTH * HEIGHT }>()
        .0
        .iter()
        .map(|picture| sharpness(picture))
        .collect();
    let candidates = candidates(&sharp);
    let Some(sharpest) = candidates.iter().copied().max_by(|a, b| sharp[*a].total_cmp(&sharp[*b]))
    else {
        bail!("there are no pictures in it");
    };

    let filter = format!(
        "fps={PER_SECOND},select={},scale={w}:{h}:force_original_aspect_ratio=decrease,\
         pad={w}:{h}:-1:-1,tile=3x3:padding={GAP}",
        candidates.iter().map(|at| format!("eq(n\\,{at})")).collect::<Vec<_>>().join("+"),
        w = SHOWN.0,
        h = SHOWN.1,
    );
    draw(tools, cut, &["-vf", &filter, "-frames:v", "1", "-q:v", "4", "pictures.jpg"])?;
    let shown = fs::read(cut.folder.join("pictures.jpg"))?;
    let cover = choose(&shown);
    let cover = cover.unwrap_or_else(|| {
        let best = candidates.iter().position(|at| *at == sharpest).unwrap_or(0);
        Cover::new(best, None, String::new())
    });
    let picture = *candidates.get(cover.picture).unwrap_or(&sharpest);

    let lettering = (look == Thumbnail::Text).then(|| lettering(&cover.text, cover.top)).flatten();
    if let Some(lettering) = &lettering {
        fs::write(cut.folder.join("thumbnail.ass"), lettering)?;
    }
    let filter = design(picture, cover.center, lettering.is_some());
    draw(
        tools,
        cut,
        &["-filter_complex", &filter, "-map", "[v]", "-frames:v", "1", "-q:v", "2", "cover.jpg"],
    )?;
    fs::rename(cut.folder.join("cover.jpg"), cut.out.with_extension("jpg"))
        .context("the thumbnail could not be saved")
}

fn draw(tools: &Tools, cut: &Cut, how: &[&str]) -> Result<()> {
    let mut command = Command::new(&tools.ffmpeg);
    command
        .current_dir(cut.folder)
        .args(["-y", "-v", "error", "-ss", &format!("{:.3}", cut.start)])
        .args(["-t", &format!("{:.3}", cut.seconds), "-i"])
        .arg(cut.source)
        .arg("-an")
        .args(how);
    good(run(&mut command, Duration::from_secs(5 * 60))?)?;
    Ok(())
}

/// How many clear edges a small gray picture has. Blurred, very dark and very bright ones have few.
fn sharpness(picture: &[u8]) -> f64 {
    let at = |x: usize, y: usize| f64::from(picture[y * WIDTH + x]);
    let mut sum = 0.0;
    for y in 1..HEIGHT - 1 {
        for x in 1..WIDTH - 1 {
            let edge = 4.0 * at(x, y) - at(x - 1, y) - at(x + 1, y) - at(x, y - 1) - at(x, y + 1);
            sum += edge * edge;
        }
    }
    let light = picture.iter().map(|dot| f64::from(*dot)).sum::<f64>() / picture.len() as f64;
    let visible = if (45.0..205.0).contains(&light) { 1.0 } else { 0.5 };
    (sum / picture.len() as f64).sqrt() * visible
}

/// The sharpest picture from each ninth of the short.
fn candidates(sharp: &[f64]) -> Vec<usize> {
    (0..CHOICE)
        .filter_map(|part| {
            (part * sharp.len() / CHOICE..(part + 1) * sharp.len() / CHOICE)
                .max_by(|a, b| sharp[*a].total_cmp(&sharp[*b]))
        })
        .collect()
}

/// The picture is a square in the middle, because Instagram shows only that part in the feed.
fn design(picture: usize, center: f64, text: bool) -> String {
    let center = center.clamp(0.0, 1.0);
    let last = if text { format!(",ass=thumbnail.ass:fontsdir={FONTS}") } else { String::new() };
    format!(
        "[0:v]fps={PER_SECOND},select=eq(n\\,{picture}),split=2[bg][fg];\
         [bg]scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,boxblur=25:5,\
         drawbox=color=black@0.45:width=iw:height=ih:t=fill[blurred];\
         [fg]scale=1080:1080:force_original_aspect_ratio=increase:flags=lanczos,\
         crop=1080:1080:clip(iw*{center:.3}-540\\,0\\,iw-1080):(ih-1080)/2[front];\
         [blurred][front]overlay=0:420,setsar=1{last},format=yuvj420p[v]"
    )
}

/// Two to four large words at the bottom or the top of the picture, the longest one in yellow.
fn lettering(text: &str, top: bool) -> Option<String> {
    let clean: String = to_roman(text)
        .chars()
        .map(|letter| if letter == '’' { '\'' } else { letter })
        .filter(|letter| {
            (letter.is_alphanumeric() && *letter < '\u{250}') || " ?!'&$%.,-".contains(*letter)
        })
        .collect::<String>()
        .to_uppercase();
    let mut words: Vec<&str> = Vec::new();
    for word in clean.split_whitespace() {
        if words.iter().map(|word| word.chars().count() + 1).sum::<usize>() + word.len() > 34 {
            break;
        }
        words.push(word);
    }
    let length = |word: &&str| word.chars().count();
    let longest = words.iter().map(length).max()?;
    let size = 132.0 * (10.5 / longest as f64).min(1.0);
    let special = words.iter().position(|word| length(word) == longest)?;
    let words: Vec<String> = words
        .iter()
        .enumerate()
        .map(|(index, word)| match index == special {
            true => format!("{{\\c&H1EFFFF&}}{word}{{\\c&HFFFFFF&}}"),
            false => word.to_string(),
        })
        .collect();
    // Where the words are, and the shadow that makes them easy to read.
    let (place, margin, shadow) = if top { (8, 460, 90) } else { (2, 450, 1130) };
    Some(format!(
        "[Script Info]
ScriptType: v4.00+
PlayResX: 1080
PlayResY: 1920
WrapStyle: 0
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, \
Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, \
Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,League Spartan Shorts,{size:.0},&H00FFFFFF,&H00FFFFFF,&H00000000,&H64000000,0,0,0,0,\
100,100,2,0,1,9,5,{place},70,70,{margin},1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.00,0:10:00.00,Default,,0,0,0,,{{\\an7\\pos(-200,{shadow})\\clip(0,420,1080,1500)\
\\1c&H000000&\\1a&H48&\\bord0\\shad0\\blur90\\p1}}m 0 0 l 1480 0 1480 700 0 700
Dialogue: 1,0:00:00.00,0:10:00.00,Default,,0,0,0,,{}
",
        words.join(" ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurred_and_black_pictures_lose_against_a_clear_one() {
        let picture =
            |dot: &dyn Fn(usize) -> u8| -> Vec<u8> { (0..WIDTH * HEIGHT).map(dot).collect() };
        let clear = sharpness(&picture(&|at| if at / 4 % 2 == 0 { 60 } else { 180 }));
        let soft = sharpness(&picture(&|at| (60 + at % WIDTH * 120 / WIDTH) as u8));
        let dark = sharpness(&picture(&|at| if at / 4 % 2 == 0 { 0 } else { 20 }));
        assert!(clear > 5.0 * soft && clear > 5.0 * dark, "{clear} {soft} {dark}");
    }

    #[test]
    fn the_pictures_to_choose_from_come_from_all_over_the_short() {
        let mut sharp = vec![1.0; 90];
        sharp[14] = 5.0;
        sharp[89] = 9.0;
        let found = candidates(&sharp);
        assert_eq!(found.len(), CHOICE);
        assert_eq!((found[1], found[8]), (14, 89));
        assert!(found.iter().enumerate().all(|(part, at)| at / 10 == part));
        assert!(candidates(&[]).is_empty());
    }

    #[test]
    fn what_the_ai_pointed_at_stays_visible() {
        let cover = |picture, area| Cover::new(picture, Some(area), String::new());
        // The face at the right of the first picture in the second row.
        let face = cover(3, [360.0, 180.0, 460.0, 220.0]);
        assert!((0.55..0.65).contains(&face.center) && !face.top, "{face:?}");
        // Close to the bottom of the last picture.
        let low = cover(8, [900.0, 800.0, 980.0, 900.0]);
        assert!((0.5..0.6).contains(&low.center) && low.top, "{low:?}");
        // A whole person, as Gemini often answers: the words must not be on the head.
        assert!(!cover(7, [712.0, 399.0, 1000.0, 466.0]).top);
        // In another picture than the one that was chosen.
        assert_eq!(cover(0, [0.0, 700.0, 100.0, 800.0]).center, 0.5);
        assert_eq!(Cover::new(0, None, String::new()).center, 0.5);
        assert!(lettering("Go", true).unwrap().contains(",8,70,70,460,1"));
    }

    #[test]
    fn the_letters_are_large_and_nothing_can_break_the_file() {
        let text = lettering("Phone books stop bullets? 🔥", false).unwrap();
        assert!(text.contains("PHONE BOOKS STOP {\\c&H1EFFFF&}BULLETS?{\\c&HFFFFFF&}\n"), "{text}");
        assert!(text.contains("Shorts,132,"));
        let text = lettering("{\\p1}Unbelievable\nexplosion", false).unwrap();
        assert!(text.contains("P1UNBELIEVABLE") && !text.contains("{\\p1}U"), "{text}");
        assert!(!text.contains("Shorts,132,"), "a long word is written smaller");
        let long = lettering("one two three four five six seven eight nine ten", false).unwrap();
        assert!(!long.contains("EIGHT"));
        assert_eq!(lettering("🔥 #", false), None);
    }

    #[test]
    #[ignore = "needs FFmpeg"]
    fn a_thumbnail_is_drawn() {
        let program = |name: &str, other: &str| std::env::var(name).unwrap_or(other.into());
        let tools = Tools {
            ffmpeg: program("FFMPEG", "ffmpeg"),
            ffprobe: program("FFPROBE", "ffprobe"),
            yt_dlp: vec![],
        };
        let folder = std::env::temp_dir().join(format!("mp-thumbnail-{}", std::process::id()));
        fs::create_dir_all(folder.join(FONTS)).unwrap();
        fs::write(folder.join(FONTS).join("subtitles.ttf"), crate::subtitles::FONT).unwrap();
        let source = folder.join("source.mp4");
        let mut command = Command::new(&tools.ffmpeg);
        command.args(["-y", "-v", "error", "-f", "lavfi", "-i"]);
        command.arg("testsrc2=s=1280x720:r=25:d=12").arg(&source);
        good(run(&mut command, Duration::from_secs(60)).unwrap()).unwrap();
        for (look, cover) in [
            (
                Thumbnail::Text,
                Some(Cover::new(7, Some([900.0, 600.0, 960.0, 660.0]), "Too close?!".into())),
            ),
            (Thumbnail::Picture, None),
        ] {
            let cut = Cut {
                folder: &folder,
                source: &source,
                start: 2.0,
                seconds: 9.0,
                subtitles: None,
                out: folder.join("abc-1.mp4"),
            };
            make(&tools, look, &cut, |shown| {
                assert!(shown.starts_with(&[0xFF, 0xD8]), "the AI is shown a JPEG");
                cover
            })
            .unwrap();
            let made = folder.join("abc-1.jpg");
            let size = fs::metadata(&made).unwrap().len();
            assert!((20_000..8_000_000).contains(&size), "{size}");
            fs::remove_file(made).unwrap();
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
