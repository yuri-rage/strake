//! Export: the video with its overlay drawn in, as an MP4 (H.264, AAC sound).
//!
//! Each frame's overlay is drawn off screen (see [`crate::raster`]) as the pane draws it, at
//! the export's size, and piped to `ffmpeg` as transparent frames; `ffmpeg` reads the video
//! from the start of the range, lays the overlay over it frame by frame, and encodes the
//! result with the sound. Frame k of the export is at the range's start + k / fps, in the
//! video and in the overlay alike.

use super::overlay::Source;
use super::{input, tool, VideoInfo, NO_FFMPEG};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Bytes of frames an export may hold at once: those being drawn, finished and waiting
/// to be written, and their buffers.
const FRAMES_BUDGET: usize = 512 << 20;

/// Which part of the video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Range {
    #[default]
    Whole,
    /// The time the plots show.
    Plots,
}

/// The exported frame size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Size {
    #[default]
    AsRecorded,
    /// The shorter side 1080 (or as recorded, if smaller).
    P1080,
    P720,
}

impl Size {
    pub const ALL: [Size; 3] = [Size::AsRecorded, Size::P1080, Size::P720];
    pub fn label(self) -> &'static str {
        match self {
            Size::AsRecorded => "As recorded",
            Size::P1080 => "1080p",
            Size::P720 => "720p",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Quality {
    #[default]
    High,
    Medium,
    Small,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::High, Quality::Medium, Quality::Small];
    pub fn label(self) -> &'static str {
        match self {
            Quality::High => "High",
            Quality::Medium => "Medium",
            Quality::Small => "Smaller file",
        }
    }
    /// x264's constant rate factor.
    fn crf(self) -> u32 {
        match self {
            Quality::High => 18,
            Quality::Medium => 23,
            Quality::Small => 28,
        }
    }
}

/// The export's choices, remembered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub range: Range,
    pub size: Size,
    pub quality: Quality,
    /// Keep the video's sound.
    pub sound: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { range: Range::Whole, size: Size::AsRecorded, quality: Quality::High, sound: true }
    }
}

/// The exported frame size for a video `w`×`h`: even (as H.264 needs), never larger than
/// recorded.
pub fn out_size(w: u32, h: u32, size: Size) -> (u32, u32) {
    let (w, h) = (w.max(2) as f64, h.max(2) as f64);
    let short = match size {
        Size::AsRecorded => f64::INFINITY,
        Size::P1080 => 1080.0,
        Size::P720 => 720.0,
    };
    let k = (short / w.min(h)).min(1.0);
    let even = |x: f64| ((x * k).round() as u32 & !1).max(2);
    (even(w), even(h))
}

/// The H.264 encoder this `ffmpeg` has (`-encoders`' listing): x264, else OpenH264, else
/// MPEG-4 part 2 (any build has it).
fn encoder(listing: &str) -> &'static str {
    let has = |name: &str| listing.lines().any(|l| l.split_whitespace().nth(1) == Some(name));
    if has("libx264") {
        "libx264"
    } else if has("libopenh264") {
        "libopenh264"
    } else {
        "mpeg4"
    }
}

/// What one export does.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub video: PathBuf,
    pub out: PathBuf,
    /// Video time of the first frame, and the length, seconds.
    pub from: f64,
    pub length: f64,
    pub fps: f64,
    pub size: (u32, u32),
    pub quality: Quality,
    pub sound: bool,
}

impl Plan {
    /// Frames in the export.
    pub fn frames(&self) -> u64 {
        (self.length * self.fps).round().max(1.0) as u64
    }

    /// `ffmpeg`'s arguments, for the encoder named.
    fn args(&self, encoder: &str) -> Vec<OsString> {
        let (w, h) = self.size;
        let fps = format!("{:.6}", self.fps);
        let mut a: Vec<OsString> = Vec::new();
        fn push(a: &mut Vec<OsString>, xs: &[&str]) {
            a.extend(xs.iter().map(OsString::from));
        }
        push(&mut a, &["-hide_banner", "-loglevel", "error", "-y"]);
        // The video (never a cover picture: `V`), from the range's start (exact: decoded from
        // the keyframe before).
        push(&mut a, &["-ss", &format!("{:.6}", self.from), "-t", &format!("{:.6}", self.length)]);
        a.extend(input(&self.video));
        // The overlay, a frame at a time on stdin.
        push(&mut a, &["-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{w}x{h}"), "-r", &fps, "-i", "pipe:0"]);
        let graph = format!(
            "[0:V:0]fps={fps},scale={w}:{h}:flags=bicubic,setsar=1[v];\
             [v][1:v]overlay=0:0:alpha=premultiplied:format=auto:shortest=1,format=yuv420p[out]"
        );
        push(&mut a, &["-filter_complex", &graph, "-map", "[out]"]);
        if self.sound {
            push(&mut a, &["-map", "0:a:0?", "-c:a", "aac", "-b:a", "192k"]);
        } else {
            push(&mut a, &["-an"]);
        }
        let crf = self.quality.crf().to_string();
        match encoder {
            "libx264" => push(&mut a, &["-c:v", "libx264", "-preset", "medium", "-crf", &crf]),
            "libopenh264" => {
                // No rate factor: a bit rate for the size and quality.
                let bpp = match self.quality {
                    Quality::High => 0.15,
                    Quality::Medium => 0.08,
                    Quality::Small => 0.04,
                };
                let rate = (w as f64 * h as f64 * self.fps * bpp).round() as u64;
                push(&mut a, &["-c:v", "libopenh264", "-b:v", &rate.to_string()])
            }
            _ => {
                let q = match self.quality {
                    Quality::High => "2",
                    Quality::Medium => "5",
                    Quality::Small => "9",
                };
                push(&mut a, &["-c:v", "mpeg4", "-q:v", q])
            }
        }
        push(&mut a, &["-movflags", "+faststart", "-f", "mp4"]);
        // Through the file protocol, so any name is a file name (see `input`).
        let mut out = OsString::from("file:");
        out.push(&self.out);
        a.push(out);
        a
    }
}

/// The plan for exporting `info`'s video (at `video`) to `out`, over video times `from`..`to`.
/// Refused over the video itself: it can't be made again.
pub fn plan(video: &Path, out: &Path, info: &VideoInfo, (from, to): (f64, f64), s: Settings) -> Result<Plan, String> {
    if crate::export::same_file(video, out) {
        return Err("choose another file than the video itself".into());
    }
    let end = if info.duration > 0.0 { info.duration } else { to };
    let (from, to) = (from.max(0.0), to.min(end));
    if to - from <= 1.0 / info.fps || to.is_nan() || from.is_nan() {
        return Err("The range holds none of the video".into());
    }
    Ok(Plan {
        video: video.to_path_buf(),
        out: out.to_path_buf(),
        from,
        length: to - from,
        fps: info.fps,
        size: out_size(info.width, info.height, s.size),
        quality: s.quality,
        sound: s.sound,
    })
}

/// An export under way.
pub struct Job {
    pub out: PathBuf,
    pub total: u64,
    done: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Result<(), String>>>>,
}

impl Job {
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    /// Once finished: how it went.
    pub fn result(&self) -> Option<Result<(), String>> {
        self.result.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// Start exporting: `src` draws the overlay (log time = `start` + video time), laid out on
/// the frame as on the video in the pane.
pub fn start(plan: Plan, src: Source, start: f64, repaint: impl Fn() + Send + 'static) -> Job {
    let done = Arc::new(AtomicU64::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let result = Arc::new(Mutex::new(None));
    let job = Job {
        out: plan.out.clone(),
        total: plan.frames(),
        done: done.clone(),
        cancel: cancel.clone(),
        result: result.clone(),
    };
    std::thread::Builder::new()
        .name("video-export".into())
        .spawn(move || {
            // Written beside its place and moved there once whole: a file it replaces stays
            // until then, and a failed or cancelled export leaves nothing.
            let tmp = crate::util::Scratch::beside(&plan.out);
            let to_tmp = Plan { out: tmp.path().to_path_buf(), ..plan.clone() };
            let r = run(&to_tmp, &src, start, &done, &cancel, &repaint)
                .and_then(|()| std::fs::rename(tmp.path(), &plan.out).map_err(|e| e.to_string()));
            drop(tmp);
            *result.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            repaint();
        })
        .expect("a thread");
    job
}

/// Wait for ffmpeg to end (after the last frame it still finishes the encoding and moves
/// the index to the front), heeding Cancel meanwhile: then it is stopped, and None.
fn finish(child: &mut std::process::Child, cancel: &AtomicBool) -> Result<Option<std::process::ExitStatus>, String> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(Some(status));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn run(
    plan: &Plan,
    src: &Source,
    start: f64,
    done: &AtomicU64,
    cancel: &AtomicBool,
    repaint: &dyn Fn(),
) -> Result<(), String> {
    let not_found = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::NotFound {
            NO_FFMPEG.to_string()
        } else {
            e.to_string()
        }
    };
    let listing =
        tool("ffmpeg").args(["-hide_banner", "-encoders"]).stdin(Stdio::null()).output().map_err(not_found)?;
    let enc = encoder(&String::from_utf8_lossy(&listing.stdout));
    let mut child = tool("ffmpeg")
        .args(plan.args(enc))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(not_found)?;
    let err = child.stderr.take().expect("piped");
    let errors = std::thread::spawn(move || super::read_errors(err));
    let mut stdin = child.stdin.take().expect("piped");
    // Frames are drawn on every core, each its next frame, and written in order as they
    // come: ffmpeg encodes meanwhile on its own threads. No frame is begun more than a
    // window ahead of the one being written, so a slow frame holds the others back rather
    // than piling finished ones up; their buffers are used again once written. Fewer workers
    // for large frames: frames in flight stay within a few hundred megabytes.
    let total = plan.frames();
    let bytes = plan.size.0 as usize * plan.size.1 as usize * 4;
    let fit = (FRAMES_BUDGET / bytes.max(1) / 3).max(1);
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 8).min(fit);
    let window = 2 * workers as u64;
    let next = AtomicU64::new(0);
    let stop = AtomicBool::new(false);
    // Frames written so far, for workers waiting to begin one.
    let written = (std::sync::Mutex::new(0u64), std::sync::Condvar::new());
    let pool: std::sync::Mutex<Vec<Vec<u8>>> = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<(u64, Vec<u8>)>(workers);
        for _ in 0..workers {
            let (tx, next, stop, written, pool) = (tx.clone(), &next, &stop, &written, &pool);
            scope.spawn(move || {
                let (w, h) = plan.size;
                // A point to a pixel: the overlay scales itself to the frame (`overlay::scaled`).
                let mut off = crate::raster::Offscreen::new(w as usize, h as usize, 1.0);
                let rect = off.rect();
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    if k >= total || stop.load(Ordering::Relaxed) {
                        break;
                    }
                    {
                        let (m, cv) = written;
                        let mut n = m.lock().unwrap_or_else(|e| e.into_inner());
                        while k >= *n + window && !stop.load(Ordering::Relaxed) {
                            n = cv.wait(n).unwrap_or_else(|e| e.into_inner());
                        }
                    }
                    let f = src.at(start + plan.from + k as f64 / plan.fps);
                    off.frame(|p| src.draw(p, rect, &f));
                    let mut buf = pool.lock().unwrap_or_else(|e| e.into_inner()).pop().unwrap_or_default();
                    buf.clear();
                    buf.extend_from_slice(&off.canvas.rgba);
                    if tx.send((k, buf)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut ahead = std::collections::BTreeMap::new();
        let mut k = 0;
        while k < total {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let frame = match ahead.remove(&k) {
                Some(f) => f,
                None => match rx.recv() {
                    Ok((j, f)) if j == k => f,
                    Ok((j, f)) => {
                        ahead.insert(j, f);
                        continue;
                    }
                    Err(_) => break,
                },
            };
            // ffmpeg stops reading once the video ends (it may be a frame short of the count).
            if stdin.write_all(&frame).is_err() {
                break;
            }
            pool.lock().unwrap_or_else(|e| e.into_inner()).push(frame);
            k += 1;
            *written.0.lock().unwrap_or_else(|e| e.into_inner()) = k;
            written.1.notify_all();
            done.store(k, Ordering::Relaxed);
            if k % 4 == 0 {
                repaint();
            }
        }
        {
            // (under the lock: a worker about to wait sees it, or is woken)
            let _n = written.0.lock().unwrap_or_else(|e| e.into_inner());
            stop.store(true, Ordering::Relaxed);
        }
        written.1.notify_all();
        // Let the workers' last sends through.
        drop(rx);
    });
    drop(stdin);
    let Some(status) = finish(&mut child, cancel)? else { return Err("Cancelled".into()) };
    let errors = errors.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(format!("FFmpeg couldn't write the video: {}", errors.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cancel while ffmpeg is still finishing stops it at once.
    #[test]
    fn cancel_stops_ffmpeg_while_it_finishes() {
        // An ffmpeg that runs for 30 s (its input read in real time).
        let Ok(mut child) = tool("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i"])
            .args(["testsrc2=size=64x36:rate=10:duration=30", "-f", "null", "-"])
            .stdin(Stdio::null())
            .spawn()
        else {
            eprintln!("ffmpeg not found: cancel not tested");
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            c.store(true, Ordering::Relaxed);
        });
        let t = std::time::Instant::now();
        assert_eq!(finish(&mut child, &cancel), Ok(None), "cancelled");
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(child.try_wait().unwrap().is_some(), "ffmpeg stopped");
    }

    #[test]
    fn sizes_are_even_and_never_larger() {
        assert_eq!(out_size(1920, 1080, Size::AsRecorded), (1920, 1080));
        assert_eq!(out_size(3840, 2160, Size::P1080), (1920, 1080));
        assert_eq!(out_size(1280, 720, Size::P1080), (1280, 720), "not made larger");
        assert_eq!(out_size(1080, 1920, Size::P720), (720, 1280), "portrait: the shorter side");
        assert_eq!(out_size(1001, 563, Size::AsRecorded), (1000, 562));
    }

    #[test]
    fn the_encoder_ffmpeg_has() {
        let list = " V....D libx264              libx264 H.264\n V....D mpeg4                MPEG-4 part 2\n";
        assert_eq!(encoder(list), "libx264");
        assert_eq!(encoder(" V....D libopenh264          OpenH264\n V....D mpeg4   x\n"), "libopenh264");
        assert_eq!(encoder(" V....D libx264rgb   x\n V....D mpeg4   x\n"), "mpeg4", "x264's RGB variant isn't it");
    }

    /// A video with sound exported with the HUD and the time over it: the right size and
    /// length, its sound kept, and the overlay in its frames (they differ from the video's
    /// where it is drawn, and match elsewhere).
    #[test]
    fn a_video_is_exported_with_its_overlay_and_sound() {
        let d = std::env::temp_dir().join(format!("strake-video-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let video = d.join("in.mp4");
        let made = tool("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x180:rate=10:duration=3")
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
            .arg(&video)
            .stdin(Stdio::null())
            .status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("ffmpeg not found: video export not tested");
            return;
        }
        let log = Arc::new(crate::test_logs::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.bin"),
        ));
        let widgets = vec![super::super::overlay::new_widget(0), super::super::overlay::new_widget(1)];
        let src = Source::of_log(log.clone(), widgets);
        let info = super::super::probe(&video).unwrap();
        let out = d.join("out: 1.mp4");
        let p = plan(&video, &out, &info, (0.5, 2.5), Settings::default()).unwrap();
        let job = start(p, src, log.t_min + 60.0, || {});
        let r = loop {
            if let Some(r) = job.result() {
                break r;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        r.unwrap();
        assert_eq!(job.done(), 20);
        let got = super::super::probe(&out).unwrap();
        assert_eq!((got.width, got.height), (320, 180));
        assert!((got.duration - 2.0).abs() < 0.15, "{}", got.duration);
        let audio = tool("ffprobe")
            .args(["-v", "error", "-select_streams", "a", "-show_entries", "stream=codec_name", "-of", "csv=p=0"])
            .args(input(&out))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&audio.stdout).trim(), "aac", "sound kept");
        // The first frame of each, side by side: the overlay changes much of the picture (the
        // HUD's ladder and boxes), and not all of it.
        let frame = |f: &Path, at: f64| {
            let o = tool("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-ss", &at.to_string()])
                .args(input(f))
                .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-"])
                .output()
                .unwrap();
            o.stdout
        };
        let (a, b) = (frame(&video, 0.5), frame(&out, 0.0));
        assert_eq!(a.len(), 320 * 180);
        let differ = a.iter().zip(&b).filter(|(x, y)| x.abs_diff(**y) > 40).count();
        let share = differ as f64 / a.len() as f64;
        assert!((0.01..0.6).contains(&share), "overlay drawn over part of the frame: {share}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The video itself is never the export's file, whichever way its path is written; and an
    /// export that fails leaves the file it was to replace as it was.
    #[test]
    fn the_video_and_the_file_replaced_are_safe() {
        let d = std::env::temp_dir().join(format!("strake-video-safe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        // Not a video: FFmpeg fails on it (as does an FFmpeg that isn't there).
        let video = d.join("in.mp4");
        std::fs::write(&video, "not a video").unwrap();
        let info = VideoInfo {
            width: 64,
            height: 36,
            fps: 10.0,
            duration: 1.0,
            created: None,
            codec: "h264".into(),
            audio: false,
        };
        let to = |out: &Path| plan(&video, out, &info, (0.0, 1.0), Settings::default());
        assert!(to(&video).is_err());
        assert!(to(&d.join("sub/../in.mp4")).is_err(), "another way to write it");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&video, d.join("link.mp4")).unwrap();
            assert!(to(&d.join("link.mp4")).is_err(), "a link to it");
        }
        let out = d.join("before.mp4");
        std::fs::write(&out, "an earlier export").unwrap();
        let log = Arc::new(crate::test_logs::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.bin"),
        ));
        let job = start(to(&out).unwrap(), Source::of_log(log, Vec::new()), 0.0, || {});
        let r = loop {
            if let Some(r) = job.result() {
                break r;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(r.is_err());
        assert_eq!(std::fs::read_to_string(&out).ok().as_deref(), Some("an earlier export"));
        let left = std::fs::read_dir(&d)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".part"));
        assert_eq!(left.count(), 0, "no partial file left");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_plan_keeps_within_the_video() {
        let info = VideoInfo {
            width: 1280,
            height: 720,
            fps: 30.0,
            duration: 10.0,
            created: None,
            codec: "h264".into(),
            audio: true,
        };
        let s = Settings::default();
        let p = plan(Path::new("v.mp4"), Path::new("o.mp4"), &info, (-5.0, 4.0), s).unwrap();
        assert_eq!((p.from, p.length, p.frames()), (0.0, 4.0, 120));
        let p = plan(Path::new("v.mp4"), Path::new("o.mp4"), &info, (8.0, 30.0), s).unwrap();
        assert_eq!((p.from, p.length), (8.0, 2.0));
        assert!(plan(Path::new("v.mp4"), Path::new("o.mp4"), &info, (12.0, 30.0), s).is_err());
    }
}
