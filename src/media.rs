//! Cutting and drawing the shorts with FFmpeg.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::config::{Look, Tools};
use crate::subtitles::FONT;
use crate::tools::{Finished, run};

/// Whisper takes files up to 25 MB; this leaves some room.
const LARGEST_AUDIO: f64 = 20.0 * 1024.0 * 1024.0;

/// The length of a video or sound file in seconds.
pub fn seconds(tools: &Tools, file: &Path) -> Result<f64> {
    let mut command = Command::new(&tools.ffprobe);
    command.args(["-v", "error", "-show_entries", "format=duration", "-of", "json"]).arg(file);
    let done = good(run(&mut command, Duration::from_secs(120))?)?;
    let data: Value = serde_json::from_str(&done.out)?;
    data["format"]["duration"]
        .as_str()
        .and_then(|text| text.parse().ok())
        .with_context(|| format!("{} has no length", file.display()))
}

/// The best sound quality (in kbit/s) that still fits into what Whisper takes.
fn bitrate(seconds: f64) -> u32 {
    let fits = LARGEST_AUDIO * 8.0 / 1000.0 / seconds.max(1.0);
    [48, 40, 32, 24, 16].into_iter().find(|rate| f64::from(*rate) <= fits).unwrap_or(8)
}

/// Takes the sound out of a video, small enough to be sent to Whisper.
pub fn sound(tools: &Tools, video: &Path, seconds: f64, out: &Path) -> Result<()> {
    let mut command = Command::new(&tools.ffmpeg);
    command
        .args(["-y", "-v", "error", "-i"])
        .arg(video)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "libmp3lame", "-b:a"])
        .arg(format!("{}k", bitrate(seconds)))
        .arg(out);
    good(run(&mut command, Duration::from_secs(20 * 60))?)?;
    Ok(())
}

/// How loud every second of a video is, in decibels.
pub fn loudness(tools: &Tools, file: &Path) -> Result<Vec<f64>> {
    let mut command = Command::new(&tools.ffmpeg);
    command.args(["-v", "error", "-i"]).arg(file).args([
        "-vn",
        "-af",
        "aresample=16000,asetnsamples=16000,astats=metadata=1:reset=1,\
         ametadata=mode=print:key=lavfi.astats.Overall.RMS_level:file=-",
        "-f",
        "null",
        "-",
    ]);
    let done = good(run(&mut command, Duration::from_secs(10 * 60))?)?;
    Ok(read_loudness(&done.out))
}

fn read_loudness(output: &str) -> Vec<f64> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix("lavfi.astats.Overall.RMS_level="))
        // Silence is "-inf".
        .map(|level| level.trim().parse().unwrap_or(f64::NEG_INFINITY).max(-90.0))
        .collect()
}

/// The folder with the font of the subtitles, next to the subtitle files.
pub const FONTS: &str = "fonts";

/// The look of every short: the video in the middle, and behind it the same video, enlarged,
/// blurred and darkened, so the space above and below it seems see-through.
fn design(subtitles: Option<&str>) -> String {
    let last = match subtitles {
        Some(file) => format!("setsar=1[base];[base]ass='{file}':fontsdir='{FONTS}'[v]"),
        None => "setsar=1[v]".into(),
    };
    format!(
        "[0:v]split=2[bg][fg];\
         [bg]scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,boxblur=25:5,\
         drawbox=color=black@0.45:width=iw:height=ih:t=fill[blurred];\
         [fg]scale=1080:1920:force_original_aspect_ratio=decrease[front];\
         [blurred][front]overlay=(W-w)/2:(H-h)/2,{last}"
    )
}

pub struct Cut<'a> {
    /// A folder for this job. The subtitle file has to be in it.
    pub folder: &'a Path,
    pub source: &'a Path,
    pub start: f64,
    pub seconds: f64,
    /// Just the name of the file: a full Windows path would confuse FFmpeg's filter language.
    pub subtitles: Option<String>,
    pub out: PathBuf,
}

/// Makes several shorts. The blur keeps only one processor core busy, so some are made at the
/// same time.
pub fn render_all(tools: &Tools, look: &Look, cuts: &[Cut]) -> Result<()> {
    for cut in cuts {
        let fonts = cut.folder.join(FONTS);
        fs::create_dir_all(&fonts)?;
        fs::write(fonts.join("subtitles.ttf"), FONT)?;
    }
    let cores = thread::available_parallelism().map_or(2, usize::from);
    for group in cuts.chunks((cores / 2).clamp(1, 3)) {
        thread::scope(|scope| {
            let running: Vec<_> =
                group.iter().map(|cut| scope.spawn(|| render(tools, look, cut))).collect();
            running.into_iter().try_for_each(|short| {
                short.join().unwrap_or_else(|_| bail!("making a short stopped unexpectedly"))
            })
        })?;
    }
    Ok(())
}

/// Makes one finished short.
fn render(tools: &Tools, look: &Look, cut: &Cut) -> Result<()> {
    let mut command = Command::new(&tools.ffmpeg);
    command
        .current_dir(cut.folder)
        .args(["-y", "-v", "error", "-ss", &format!("{:.3}", cut.start), "-i"])
        .arg(cut.source)
        .args(["-t", &format!("{:.3}", cut.seconds), "-sws_flags", "bicubic"])
        .args(["-filter_complex", &design(cut.subtitles.as_deref()), "-map", "[v]", "-map", "0:a?"])
        .args(["-threads", "0", "-r", "30", "-g", "60", "-c:v", "libx264"])
        .args(["-preset", &look.preset, "-crf", &look.crf.to_string()])
        .args(["-profile:v", "high", "-level:v", "4.0", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac", "-b:a", "192k", "-ar", "44100", "-ac", "2"])
        .args(["-movflags", "+faststart"])
        .arg(&cut.out);
    good(run(&mut command, Duration::from_secs(30 * 60))?)?;

    let made = seconds(tools, &cut.out)?;
    if (made - cut.seconds).abs() > 2.0 {
        let _ = fs::remove_file(&cut.out);
        bail!("the short came out {made:.0} seconds long instead of {:.0}", cut.seconds);
    }
    Ok(())
}

pub fn good(done: Finished) -> Result<Finished> {
    if done.ok {
        return Ok(done);
    }
    let lines: Vec<&str> = done.err.trim().lines().collect();
    bail!("FFmpeg: {}", lines[lines.len().saturating_sub(4)..].join(" | "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_files_always_fit() {
        for minutes in [1.0, 30.0, 60.0, 90.0, 120.0] {
            let bytes = f64::from(bitrate(minutes * 60.0)) * 1000.0 / 8.0 * minutes * 60.0;
            assert!(bytes <= LARGEST_AUDIO, "{minutes} minutes");
        }
        assert_eq!(bitrate(600.0), 48);
    }

    #[test]
    fn silence_is_quiet_and_not_missing() {
        let output = "frame:0    pts:0       pts_time:0\nlavfi.astats.Overall.RMS_level=-inf\n\
                      frame:1    pts:16000   pts_time:1\r\nlavfi.astats.Overall.RMS_level=-14.92\r\n";
        assert_eq!(read_loudness(output), [-90.0, -14.92]);
    }

    /// The see-through design of the Python version. Only the font folder is new.
    #[test]
    fn the_design_is_the_same_as_in_the_old_version() {
        assert_eq!(
            design(Some("1.ass")),
            "[0:v]split=2[bg][fg];[bg]scale=1080:1920:force_original_aspect_ratio=increase,\
             crop=1080:1920,boxblur=25:5,drawbox=color=black@0.45:width=iw:height=ih:t=fill[blurred];\
             [fg]scale=1080:1920:force_original_aspect_ratio=decrease[front];\
             [blurred][front]overlay=(W-w)/2:(H-h)/2,setsar=1[base];[base]ass='1.ass':fontsdir='fonts'[v]"
        );
    }

    /// Run with `cargo test -- --ignored`, with FFmpeg installed (or FFMPEG and FFPROBE set).
    #[test]
    #[ignore = "needs FFmpeg"]
    fn a_short_has_the_size_and_sound_the_platforms_want() {
        let program = |name: &str, other: &str| std::env::var(name).unwrap_or(other.into());
        let tools = Tools {
            ffmpeg: program("FFMPEG", "ffmpeg"),
            ffprobe: program("FFPROBE", "ffprobe"),
            yt_dlp: vec![],
        };
        let folder = std::env::temp_dir().join(format!("mp-render-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (source, out) = (folder.join("source.mp4"), folder.join("new.mp4"));
        let mut film = Command::new(&tools.ffmpeg);
        film.args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440", "-t", "25", "-c:v", "libx264"])
            .args(["-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&source);
        good(run(&mut film, Duration::from_secs(60)).unwrap()).unwrap();
        fs::write(folder.join("1.ass"), include_str!("../tests/data/subtitles.ass")).unwrap();
        let cut = Cut {
            folder: &folder,
            source: &source,
            start: 3.0,
            seconds: 5.0,
            subtitles: Some("1.ass".into()),
            out: out.clone(),
        };
        render_all(&tools, &Look::default(), &[cut]).unwrap();

        let mut look = Command::new(&tools.ffprobe);
        look.args(["-v", "error", "-of", "csv=p=0", "-show_entries"])
            .arg("stream=codec_name,width,height,r_frame_rate,sample_rate,channels")
            .arg(&out);
        let streams = good(run(&mut look, Duration::from_secs(60)).unwrap()).unwrap().out;
        let lines: Vec<&str> = streams.lines().map(str::trim).collect();
        assert_eq!(lines, ["h264,1080,1920,30/1", "aac,44100,2,0/0"]);

        let heard = folder.join("sound.mp3");
        sound(&tools, &source, 25.0, &heard).unwrap();
        assert!((seconds(&tools, &heard).unwrap() - 25.0).abs() < 1.0);
    }
}
