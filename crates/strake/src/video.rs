//! Video alongside the log: a camera's recording (FPV, gimbal, a phone on the ground) shown
//! at the cursor, in step with the plots, map and HUD.
//!
//! Decoding is done by the system's `ffmpeg` and `ffprobe` programs, run as needed: they
//! read every format a camera writes (H.264, H.265, AV1, ProRes…), with the hardware and
//! codecs the system has, and Strake needs no video libraries of its own to build. Without
//! them the pane says how to get them.
//!
//! One `ffmpeg` at a time streams frames from a point in the video, scaled down to
//! [`MAX_SIDE`]; the worker reads on while the wanted time moves forward (playback) and
//! starts a new one when it jumps (a click elsewhere, or dragging the cursor back).

pub mod export;
pub mod overlay;
pub mod overlay_ui;
pub use overlay_ui::{
    add as add_overlay_widget, apply_preset as apply_overlay_preset, load_layout, save_layout,
    set_editing as edit_overlay,
};
pub mod script;
pub mod sound;
pub mod webtools;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Frames are decoded at most this wide: enough for a pane, and a 4K video's frames stay
/// quick to pass along.
pub const MAX_SIDE: u32 = 1280;
/// A wanted time this far ahead of the frame being read is reached by reading on; further,
/// by starting again from there (a seek decodes from the keyframe before it, usually
/// faster than decoding seconds of frames).
const READ_ON: f64 = 3.0;

/// What `ffprobe` tells of a video.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    /// Frame size as shown (after the rotation a phone records).
    pub width: u32,
    pub height: u32,
    /// Frames a second.
    pub fps: f64,
    /// Seconds.
    pub duration: f64,
    /// The file's `creation_time`, Unix seconds, as written (cameras differ in what it
    /// means: see [`guess_start`]).
    pub created: Option<f64>,
    pub codec: String,
    /// The file has a sound track.
    pub audio: bool,
}

/// A program of FFmpeg's, run without a console window flashing up on Windows.
fn tool(name: &str) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program(name));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Where to run `name` from: as found on the PATH. On macOS an app started from the Finder
/// or the Dock doesn't get the shell's PATH, so where Homebrew and MacPorts install it is
/// tried too.
fn program(name: &str) -> std::ffi::OsString {
    #[cfg(target_os = "macos")]
    {
        let on_path =
            std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()));
        if !on_path {
            for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"] {
                let p = Path::new(dir).join(name);
                if p.is_file() {
                    return p.into_os_string();
                }
            }
        }
    }
    name.into()
}

/// A file to read, as FFmpeg's programs are given it: through the file protocol only, so a
/// name with a colon (`12:00:00.mp4`) or starting with `-` is still a file name, and a file
/// that names others (a playlist) can't reach beyond local files.
fn input(path: &Path) -> [std::ffi::OsString; 4] {
    let mut f = std::ffi::OsString::from("file:");
    f.push(path);
    ["-protocol_whitelist".into(), "file".into(), "-i".into(), f]
}

/// Why video can't be shown, when `ffmpeg`/`ffprobe` aren't there.
pub const NO_FFMPEG: &str = "Video needs FFmpeg's ffmpeg and ffprobe programs on the PATH. \
     Install FFmpeg (ffmpeg.org, or your package manager: apt install ffmpeg, brew install ffmpeg, \
     winget install ffmpeg), then open the video again.";

/// Read a video's size, rate, length and creation time (for the tests: see
/// [`probe_while`]).
#[cfg(test)]
pub fn probe(path: &Path) -> Result<VideoInfo, String> {
    probe_while(path, &|| true)
}

/// Read a video's size, rate, length and creation time; given up (the measuring ffprobe
/// killed) once `wanted` says the video is no longer wanted (closed while a long file is
/// measured).
fn probe_while(path: &Path, wanted: &dyn Fn() -> bool) -> Result<VideoInfo, String> {
    let out = tool("ffprobe")
        .args(["-v", "error", "-print_format", "json", "-show_streams", "-show_format"])
        .args(input(path))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { NO_FFMPEG.to_string() } else { e.to_string() })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("not a video FFmpeg can read: {}", err.trim()));
    }
    let mut info = parse_probe(&String::from_utf8_lossy(&out.stdout))?;
    if info.duration == 0.0 {
        info.duration = measure(path, info.fps, wanted).unwrap_or(0.0);
    }
    Ok(info)
}

/// The length of a video whose file doesn't say it (one written as a stream, a recording cut
/// off): from the times of its packets, which reads the whole file.
fn measure(path: &Path, fps: f64, wanted: &dyn Fn() -> bool) -> Option<f64> {
    let mut child = tool("ffprobe")
        .args(["-v", "error", "-select_streams", "V:0", "-show_entries", "packet=pts_time", "-of", "csv=p=0"])
        .args(input(path))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Read on its own thread (a long answer would fill the pipe), while this one checks
    // that the video is still wanted.
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if wanted() => std::thread::sleep(std::time::Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = reader.join().ok()?;
    let text = String::from_utf8_lossy(&out);
    let times = text.lines().filter_map(|l| l.trim_end_matches(',').parse::<f64>().ok()).filter(|t| t.is_finite());
    let (a, b) = times.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| (a.min(t), b.max(t)));
    (b >= a).then_some(b - a + 1.0 / fps)
}

/// `ffprobe -print_format json -show_streams -show_format`'s answer.
fn parse_probe(json: &str) -> Result<VideoInfo, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let streams = v["streams"].as_array().map(Vec::as_slice).unwrap_or_default();
    let kind = |s: &serde_json::Value| s["codec_type"].as_str().unwrap_or("").to_string();
    // The first video stream that is the video, not a cover picture.
    let s = streams
        .iter()
        .find(|s| kind(s) == "video" && s["disposition"]["attached_pic"].as_i64() != Some(1))
        .ok_or("the file has no video stream")?;
    let audio = streams.iter().any(|s| kind(s) == "audio");
    let num = |x: &serde_json::Value| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok()));
    let rate = |x: &serde_json::Value| {
        let (a, b) = x.as_str()?.split_once('/')?;
        let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
        // (some files give a clock's rate, 90000/1, as the frames')
        (a > 0.0 && b > 0.0).then_some(a / b).filter(|f| *f < 1000.0)
    };
    let (mut width, mut height) = (num(&s["width"]).unwrap_or(0.0) as u32, num(&s["height"]).unwrap_or(0.0) as u32);
    if width == 0 || height == 0 {
        return Err("the video stream has no frame size".into());
    }
    // A phone held upright records its frames sideways with a rotation to show them by;
    // ffmpeg turns them, so the frames come out the other way round.
    let rotation = s["side_data_list"]
        .as_array()
        .and_then(|l| l.iter().find_map(|d| num(&d["rotation"])))
        .or_else(|| num(&s["tags"]["rotate"]))
        .unwrap_or(0.0);
    if (rotation.rem_euclid(180.0) - 90.0).abs() < 1.0 {
        std::mem::swap(&mut width, &mut height);
    }
    let fps = rate(&s["avg_frame_rate"]).or_else(|| rate(&s["r_frame_rate"])).unwrap_or(30.0);
    // (0 when unknown: a damaged or odd file can give anything)
    let duration = num(&v["format"]["duration"])
        .or_else(|| num(&s["duration"]))
        .filter(|d| d.is_finite() && *d >= 0.0)
        .unwrap_or(0.0);
    let created = v["format"]["tags"]["creation_time"]
        .as_str()
        .or_else(|| s["tags"]["creation_time"].as_str())
        .and_then(|t| t.parse::<jiff::Timestamp>().ok())
        .map(|t| t.as_millisecond() as f64 / 1000.0)
        // Cameras without a clock write 1970 or 1904 (QuickTime's epoch).
        .filter(|t| *t > 946_684_800.0);
    let codec = s["codec_name"].as_str().unwrap_or("").to_string();
    Ok(VideoInfo { width, height, fps, duration, created, codec, audio })
}

/// The size frames are decoded at: the video's, its longer side at most [`MAX_SIDE`]
/// (a portrait video too), even sizes.
pub fn decode_size(info: &VideoInfo) -> (u32, u32) {
    let (w, h) = (info.width.max(1) as f64, info.height.max(1) as f64);
    let k = (MAX_SIDE as f64 / w.max(h)).min(1.0);
    let even = |x: f64| ((x * k).round() as u32 & !1).max(2);
    (even(w), even(h))
}

/// The start of the frame on screen at video time `t`: the last one starting at or before
/// it, within the video (when its length is known).
pub fn frame_start(info: &VideoInfo, t: f64) -> f64 {
    let t = if info.duration > 0.0 { t.min((info.duration - 1.0 / info.fps).max(0.0)) } else { t };
    (t.max(0.0) * info.fps + 1e-6).floor() / info.fps
}

/// A decoded frame.
pub struct Frame {
    /// Video time, seconds from its start.
    pub t: f64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// What the pane shows: the video's details once read, the latest frame, or why there is
/// none.
#[derive(Default)]
pub struct Shown {
    pub info: Option<VideoInfo>,
    pub frame: Option<Arc<Frame>>,
    pub error: Option<String>,
    /// Bumped with each new frame, for the pane to upload it once.
    pub generation: u64,
}

/// Decodes frames of one video on its own thread, for the times asked of it.
pub struct Player {
    pub path: PathBuf,
    want: Sender<f64>,
    /// The last time asked (its bits), so asking again doesn't wake the worker.
    asked: std::sync::atomic::AtomicU64,
    pub shown: Arc<Mutex<Shown>>,
}

impl Player {
    /// Start the decoder of `path`, on its own thread: it reads the video's details first
    /// ([`Player::info`]; a slow drive or a damaged file holds up nothing else), then
    /// decodes the frames asked for. `repaint` is called when either is ready.
    pub fn open(path: &Path, repaint: impl Fn() + Send + 'static) -> Result<Player, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let shown = Arc::new(Mutex::new(Shown::default()));
        let (p, s) = (path.to_path_buf(), shown.clone());
        std::thread::Builder::new()
            .name("video".into())
            .spawn(move || {
                // (given up once the player is dropped: this thread's is the last copy)
                let r = probe_while(&p, &|| Arc::strong_count(&s) > 1);
                let mut sh = s.lock().unwrap_or_else(|e| e.into_inner());
                match &r {
                    Ok(info) => sh.info = Some(info.clone()),
                    Err(e) => sh.error = Some(e.clone()),
                }
                sh.generation += 1;
                drop(sh);
                repaint();
                if let Ok(info) = r {
                    worker(&p, &info, rx, &s, repaint);
                }
            })
            .map_err(|e| e.to_string())?;
        let asked = std::sync::atomic::AtomicU64::new(f64::NAN.to_bits());
        Ok(Player { path: path.to_path_buf(), want: tx, asked, shown })
    }

    /// The video's details, once read.
    pub fn info(&self) -> Option<VideoInfo> {
        self.shown().info.clone()
    }

    /// Ask for the frame at video time `t` (seconds from its start).
    pub fn seek(&self, t: f64) {
        use std::sync::atomic::Ordering::Relaxed;
        if self.asked.swap(t.to_bits(), Relaxed) != t.to_bits() {
            let _ = self.want.send(t);
        }
    }

    pub fn shown(&self) -> std::sync::MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A running `ffmpeg` streaming raw frames from `start`.
struct Stream {
    child: Child,
    start: f64,
    /// Frames read so far.
    read: u64,
    fps: f64,
    size: (u32, u32),
    /// The last whole frame read, and the buffer the next is read into: frames read on past
    /// cost no allocation each.
    frame: Vec<u8>,
    spare: Vec<u8>,
    /// What `ffmpeg` says on its error output, read as it comes (left unread, a damaged
    /// video's messages would fill the pipe and stop `ffmpeg`, and the worker with it): the
    /// last few kilobytes.
    errors: Option<std::thread::JoinHandle<String>>,
}

/// Bytes of `ffmpeg`'s error output kept.
const ERRORS_KEPT: usize = 8 << 10;

/// Read `ffmpeg`'s error output to its end, keeping the last few kilobytes.
fn read_errors(mut err: impl Read) -> String {
    let mut kept: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    while let Ok(n @ 1..) = err.read(&mut chunk) {
        kept.extend_from_slice(&chunk[..n]);
        if kept.len() > 2 * ERRORS_KEPT {
            kept.drain(..kept.len() - ERRORS_KEPT);
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

impl Stream {
    fn open(path: &Path, start: f64, fps: f64, size: (u32, u32)) -> Result<Stream, String> {
        let mut child = tool("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            // Before -i: a fast seek to the keyframe before, then decoding up to `start`
            // exactly; the output's times then count from `start`.
            .args(["-ss", &format!("{start:.6}")])
            .args(input(path))
            // The video, never a cover picture (`V`: the stream `probe` reads).
            .args(["-an", "-sn", "-dn", "-map", "0:V:0"])
            // A constant rate, so frame k is at start + k / fps.
            .args(["-vf", &format!("fps={fps},scale={}:{}:flags=bilinear", size.0, size.1)])
            .args(["-pix_fmt", "rgba", "-f", "rawvideo", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(
                |e| if e.kind() == std::io::ErrorKind::NotFound { NO_FFMPEG.to_string() } else { e.to_string() },
            )?;
        let err = child.stderr.take().expect("piped");
        let errors = std::thread::Builder::new().name("ffmpeg-errors".into()).spawn(move || read_errors(err)).ok();
        Ok(Stream { child, start, read: 0, fps, size, frame: Vec::new(), spare: Vec::new(), errors })
    }

    /// The time of the next frame to be read.
    fn next_t(&self) -> f64 {
        self.start + self.read as f64 / self.fps
    }

    /// Read the next frame (kept until [`Stream::take`] or the next read): its time, or
    /// None at the end of the video (or an error, as text). The frame read before stays
    /// if there is no next one.
    fn read_next(&mut self) -> Result<Option<f64>, String> {
        let (w, h) = self.size;
        self.spare.resize(w as usize * h as usize * 4, 0);
        let out = self.child.stdout.as_mut().expect("piped");
        let mut got = 0;
        while got < self.spare.len() {
            match out.read(&mut self.spare[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        if got < self.spare.len() {
            // The end: an error only if ffmpeg says it failed. Errors it got past (a damaged
            // frame, common in camera files) are written out too, and aren't the end's.
            let ok = self.child.wait().is_ok_and(|s| s.success());
            let err = self.errors.take().and_then(|h| h.join().ok()).unwrap_or_default();
            return match (ok, err.trim()) {
                (true, _) => Ok(None),
                (false, "") => Err("ffmpeg stopped with an error".into()),
                (false, e) => Err(e.to_string()),
            };
        }
        std::mem::swap(&mut self.frame, &mut self.spare);
        let t = self.next_t();
        self.read += 1;
        Ok(Some(t))
    }

    /// A frame's buffer, done with: read into again rather than a new one.
    fn give_back(&mut self, buf: Vec<u8>) {
        // The next frame is read into `spare` (left empty once a frame is taken).
        if self.spare.is_empty() {
            self.spare = buf;
        }
    }

    /// The frame last read, at `t`, handed over.
    fn take(&mut self, t: f64) -> Frame {
        let (width, height) = self.size;
        Frame { t, width, height, rgba: std::mem::take(&mut self.frame) }
    }

    /// The next frame, or None at the end of the video (or an error, as text).
    #[cfg(test)]
    fn next(&mut self) -> Result<Option<Frame>, String> {
        Ok(self.read_next()?.map(|t| self.take(t)))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The decoder's thread: for each time asked (the latest, when several wait), the frame
/// showing then: the last one starting at or before it.
fn worker(path: &Path, info: &VideoInfo, rx: Receiver<f64>, shown: &Mutex<Shown>, repaint: impl Fn()) {
    let size = decode_size(info);
    let half = 0.5 / info.fps;
    let mut stream: Option<Stream> = None;
    // The frame shown, to not decode it again.
    let mut have: Option<f64> = None;
    // Shows the frame, or the error. Returns the frame shown before's buffer, when the pane
    // isn't holding it, to decode into again (a frame is megabytes).
    let publish = |r: Result<Frame, String>| -> Option<Vec<u8>> {
        let mut s = shown.lock().unwrap_or_else(|e| e.into_inner());
        let mut old = None;
        match r {
            Ok(f) => {
                old = s.frame.replace(Arc::new(f));
                s.error = None;
            }
            Err(e) => s.error = Some(e),
        }
        s.generation += 1;
        drop(s);
        repaint();
        old.and_then(|f| Arc::try_unwrap(f).ok()).map(|f| f.rgba)
    };
    // A time asked for while reading on to the one before.
    let mut newer: Option<f64> = None;
    loop {
        // Wait for a time; take the newest of those waiting.
        let mut t = match newer.take().map_or_else(|| rx.recv_timeout(Duration::from_secs(30)), Ok) {
            Ok(t) => t,
            // Idle: let the paused ffmpeg go (it holds the file and some memory).
            Err(RecvTimeoutError::Timeout) => {
                stream = None;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        while let Ok(n) = rx.try_recv() {
            t = n;
        }
        // The frame on screen at time t: the one starting at or before it.
        let target = frame_start(info, t);
        if have.is_some_and(|h| (h - target).abs() < half) {
            continue;
        }
        let reusable = stream.as_ref().is_some_and(|s| s.next_t() <= target + half && target - s.next_t() < READ_ON);
        if !reusable {
            stream = None;
            match Stream::open(path, target, info.fps, size) {
                Ok(s) => stream = Some(s),
                Err(e) => {
                    publish(Err(e));
                    continue;
                }
            }
        }
        let s = stream.as_mut().expect("a stream");
        // Read on to the frame wanted, giving up on it when a newer time is asked for.
        let mut frame = None;
        loop {
            match s.read_next() {
                Ok(Some(ft)) => {
                    frame = Some(ft);
                    if ft >= target - half {
                        break;
                    }
                    if let Ok(n) = rx.try_recv() {
                        newer = Some(n);
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    publish(Err(format!("FFmpeg: {e}")));
                    frame = None;
                    stream = None;
                    break;
                }
            }
        }
        if newer.is_some() {
            continue;
        }
        if let (Some(ft), Some(s)) = (frame, stream.as_mut()) {
            have = Some(ft);
            let f = s.take(ft);
            if let Some(buf) = publish(Ok(f)) {
                if let Some(s) = stream.as_mut() {
                    s.give_back(buf);
                }
            }
        } else if stream.as_ref().is_some_and(|s| s.read == 0) {
            // Nothing at all from there: the end of a video shorter than it said. The frame
            // shown before stays; with none, say so rather than wait for one.
            stream = None;
            if have.is_none() {
                publish(Err("No picture could be read at this time in the video".into()));
            }
        }
    }
}

/// How a video's start was placed on the log, before the user syncs it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Guess {
    /// The file's creation time, read as UTC, the start of the recording.
    UtcStart,
    /// Read as UTC, the end of the recording (some phones write it when they stop).
    UtcEnd,
    /// Read as local time (cameras without a time zone write their clock as if UTC).
    LocalStart,
    LocalEnd,
    /// Nothing to go on: the video starts with the log.
    LogStart,
}

impl Guess {
    pub fn describe(self) -> &'static str {
        match self {
            Guess::UtcStart => "from the file's creation time (UTC, start of recording)",
            Guess::UtcEnd => "from the file's creation time (UTC, end of recording)",
            Guess::LocalStart => "from the file's creation time (local time, start of recording)",
            Guess::LocalEnd => "from the file's creation time (local time, end of recording)",
            Guess::LogStart => "at the log's start (the file has no creation time to go on)",
        }
    }
}

/// Where the video's start most likely falls in the log's time (seconds), and how it was
/// read: the first reading of its creation time that puts the video over the log, in the
/// order cameras most often mean it. `utc_offset`: the log's UTC at time 0; `local`: the
/// local time zone's offset from UTC, seconds.
pub fn guess_start(info: &VideoInfo, log_span: (f64, f64), utc_offset: Option<f64>, local: f64) -> (f64, Guess) {
    let (Some(c), Some(u)) = (info.created, utc_offset) else { return (log_span.0, Guess::LogStart) };
    let d = info.duration;
    let candidates = [
        (c - u, Guess::UtcStart),
        (c - d - u, Guess::UtcEnd),
        (c - local - u, Guess::LocalStart),
        (c - local - d - u, Guess::LocalEnd),
    ];
    let overlaps = |s: f64| s < log_span.1 && s + d > log_span.0;
    candidates.into_iter().find(|(s, _)| overlaps(*s)).unwrap_or((log_span.0, Guess::LogStart))
}

#[cfg(test)]
/// A 4 s, 10 fps test video whose frames each show a different picture, made with
/// ffmpeg's own test source; None (the test passes over video) without ffmpeg.
pub(crate) fn test_video(dir: &Path) -> Option<PathBuf> {
    make_test_video(dir, false)
}

#[cfg(test)]
/// As [`test_video`], with a 440 Hz tone as its sound.
pub(crate) fn test_video_with_sound(dir: &Path) -> Option<PathBuf> {
    make_test_video(dir, true)
}

#[cfg(test)]
fn make_test_video(dir: &Path, sound: bool) -> Option<PathBuf> {
    let p = dir.join("test.mp4");
    let mut cmd = tool("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=320x180:rate=10:duration=4");
    if sound {
        cmd.args(["-f", "lavfi", "-i", "sine=frequency=440:duration=4", "-c:a", "aac"]);
    }
    let ok = cmd
        .args(["-c:v", "libx264", "-g", "15", "-pix_fmt", "yuv420p"])
        .args(["-metadata", "creation_time=2026-12-19T12:00:00Z"])
        .arg(&p)
        .stdin(Stdio::null())
        .status()
        .ok()?;
    ok.success().then_some(p)
}

/// Extensions offered for videos, and taken as one when dropped on the window.
pub const EXTENSIONS: [&str; 10] = ["mp4", "mov", "mkv", "m4v", "avi", "webm", "ts", "mts", "lrv", "insv"];

/// Whether `path` is a video, by its extension.
pub fn is_video(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// A log's video, remembered: which file, and where its start falls in the log. Found by
/// the flight (as notes are), so a slice, a renamed copy or an anonymized copy of the log
/// finds it too; by the log's file where the flight isn't known.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VideoLink {
    pub log: PathBuf,
    /// The flight the log records.
    #[serde(default)]
    pub key: Option<crate::notes::FlightKey>,
    pub video: PathBuf,
    /// The log time (seconds, the log's own) at the video's first frame.
    pub start: f64,
    /// The user placed it (Sync), rather than it being guessed.
    #[serde(default)]
    pub synced: bool,
}

/// Videos remembered, newest first; older ones beyond this are forgotten.
const LINKS_KEPT: usize = 100;

/// The Video pane's state.
#[derive(Default)]
pub struct VideoPane {
    pub player: Option<Player>,
    /// The log the pane was last set up for (by its id: two live logs have no file).
    for_log: Option<Option<crate::state::LogId>>,
    /// Where the video's start falls in the log's time, and how that was found.
    pub start: f64,
    pub guess: Option<Guess>,
    /// `start` is set: remembered, or guessed once the video's details were read.
    placed: bool,
    /// Syncing: the video is moved on its own, to the moment shown at the cursor.
    pub syncing: bool,
    pub sync_t: f64,
    pub error: Option<String>,
    texture: Option<(egui::TextureHandle, u64)>,
    /// Where the video was last shown in the pane (its picture, not the pane around it).
    pub shown: Option<egui::Rect>,
    /// Editing the overlay's layout.
    pub edit: overlay_ui::EditState,
    /// The export's choices are shown.
    pub exporting: bool,
    /// An export waiting for the overlay's values to be read, then under way. Neither
    /// depends on the video staying open: the export has its own copy of what it needs.
    pub waiting: Option<Waiting>,
    pub job: Option<export::Job>,
    /// The sound player, while a video is open (it holds the output device).
    pub sound: Option<sound::Sound>,
    /// The frame the pane was last drawn in: a hidden pane is silent.
    drawn: u64,
}

/// An export planned, waiting for the overlay's values: of the log shown when it was asked
/// for, with the video's start in it then (another log shown meanwhile changes neither).
pub struct Waiting {
    pub plan: export::Plan,
    pub log: crate::state::LogId,
    pub start: f64,
    /// The plot active then, whose series Plot values shows (another may be made active
    /// while the values are read).
    pub plot: Option<u64>,
}

/// The current log's file.
fn log_path(st: &crate::state::AppState) -> Option<PathBuf> {
    st.current_log().and_then(|l| l.log.path.clone())
}

/// The current log's flight.
fn log_key(st: &crate::state::AppState) -> Option<crate::notes::FlightKey> {
    st.current_log().and_then(|l| st.notes.key(l.id))
}

/// Whether `k` is the video of the log at `path`, whose flight is `key`: the same flight,
/// or (where either flight isn't known) the same file.
fn is_for(k: &VideoLink, path: &Path, key: Option<&crate::notes::FlightKey>) -> bool {
    match (&k.key, key) {
        (Some(a), Some(b)) => a.matches(b),
        _ => k.log == path,
    }
}

/// The current log's remembered video.
fn link(st: &crate::state::AppState) -> Option<&VideoLink> {
    let lp = log_path(st)?;
    let key = log_key(st);
    st.settings.video_links.iter().find(|k| is_for(k, &lp, key.as_ref()))
}

/// Open `path` as the current log's video: placed as remembered, or guessed from its
/// creation time. Shows the Video pane.
pub fn open(ctx: &egui::Context, st: &mut crate::state::AppState, path: &Path) {
    st.show_pane = Some("Video");
    let Some(l) = st.current_log() else {
        st.notices.push(("Open a log first: the video plays alongside it".into(), true));
        return;
    };
    let (id, log, t_min) = (l.id, l.log.path.clone(), l.log.t_min);
    let c = ctx.clone();
    let p = match Player::open(path, move || c.request_repaint()) {
        Ok(p) => p,
        Err(e) => {
            st.video.error = Some(e);
            return;
        }
    };
    let remembered = link(st).filter(|k| k.video == path).cloned();
    let v = &mut st.video;
    v.player = Some(p);
    v.for_log = Some(Some(id));
    // Not synced: guessed once the video's details are read (see `place`), and labeled so.
    v.start = remembered.as_ref().map_or(t_min, |k| k.start);
    v.placed = remembered.as_ref().is_some_and(|k| k.synced);
    v.guess = None;
    v.syncing = false;
    v.sync_t = 0.0;
    v.error = None;
    v.texture = None;
    if let (Some(lp), Some(k)) = (log, remembered) {
        let key = log_key(st).or(k.key);
        remember(st, VideoLink { log: lp, key, ..k });
    }
}

/// Place a video not remembered for the log, once its details are read: its start guessed
/// from its creation time, and remembered so.
fn place(st: &mut crate::state::AppState, info: &VideoInfo) {
    if st.video.placed {
        return;
    }
    let Some(l) = st.current_log() else { return };
    let (span, utc, log) = ((l.log.t_min, l.log.t_max), l.log.utc_offset, l.log.path.clone());
    // The local zone's offset when the video was made (not now: daylight saving may differ).
    let at =
        info.created.and_then(|c| jiff::Timestamp::from_second(c as i64).ok()).unwrap_or_else(jiff::Timestamp::now);
    let local = jiff::tz::TimeZone::try_system().map_or(0, |tz| tz.to_offset(at).seconds()) as f64;
    let (start, guess) = guess_start(info, span, utc, local);
    let v = &mut st.video;
    v.start = start;
    v.guess = Some(guess);
    v.placed = true;
    let video = v.player.as_ref().map(|p| p.path.clone());
    if let (Some(lp), Some(video)) = (log, video) {
        let key = log_key(st);
        remember(st, VideoLink { log: lp, key, video, start, synced: false });
    }
}

/// Keep `link` as its log's video (first in the list).
fn remember(st: &mut crate::state::AppState, link: VideoLink) {
    let links = &mut st.settings.video_links;
    links.retain(|k| !is_for(k, &link.log, link.key.as_ref()));
    links.insert(0, link);
    links.truncate(LINKS_KEPT);
}

/// Ask for a video file, and open it.
pub fn open_dialog(ctx: &egui::Context, st: &mut crate::state::AppState) {
    let mut exts: Vec<String> = EXTENSIONS.iter().map(|e| e.to_string()).collect();
    exts.extend(EXTENSIONS.iter().map(|e| e.to_uppercase()));
    if let Some(f) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
        .add_filter("Videos", &exts)
        .add_filter("All files", &["*"])
        .pick_file()
    {
        crate::dialogs::used(crate::dialogs::Dir::Open, &f);
        open(ctx, st, &f);
    }
}

/// Start syncing, from the frame shown.
pub fn start_sync(st: &mut crate::state::AppState) {
    let v = &mut st.video;
    // (a video read: not while it is, nor a file that isn't one)
    if v.player.as_ref().is_none_or(|p| p.info().is_none()) {
        return;
    }
    let shown = v.player.as_ref().and_then(|p| p.shown().frame.as_ref().map(|f| f.t));
    v.sync_t = shown.unwrap_or(0.0);
    v.syncing = true;
    st.show_pane = Some("Video");
}

/// Close the current log's video (and forget it for that log).
pub fn close(st: &mut crate::state::AppState) {
    if let Some(lp) = log_path(st) {
        let key = log_key(st);
        st.settings.video_links.retain(|k| !is_for(k, &lp, key.as_ref()));
    }
    forget_video(&mut st.video);
}

/// No video in the pane, and nothing of the last one's (an export goes on).
fn forget_video(v: &mut VideoPane) {
    v.player = None;
    v.texture = None;
    v.error = None;
    v.syncing = false;
    v.shown = None;
    v.exporting = false;
    v.edit.stop();
}

/// Drop the video of a log no longer shown, while the pane isn't drawn (it follows the
/// log when it is): so nothing plays or holds memory for a log closed or switched away
/// from, and the palette's video commands act on the log shown. Called every frame.
pub fn drop_stale(st: &mut crate::state::AppState) {
    let lp = st.current_log().map(|l| l.id);
    if st.video.for_log.is_some_and(|f| f != lp) {
        st.video.for_log = None;
        forget_video(&mut st.video);
    }
}

/// Follow the current log: its remembered video, or none.
fn follow_log(ctx: &egui::Context, st: &mut crate::state::AppState) {
    let lp = st.current_log().map(|l| l.id);
    if st.video.for_log == Some(lp) {
        return;
    }
    // From another log's video (not the first set up, which has nothing to forget).
    if st.video.for_log.replace(lp).is_some() {
        forget_video(&mut st.video);
    }
    if let Some(k) = link(st).cloned() {
        if k.video.exists() {
            open(ctx, st, &k.video);
        } else {
            st.video.error = Some(format!("This log's video is no longer there: {}", k.video.display()));
        }
    }
}

/// Seconds as `1:02.5` or `12.5 s`.
fn span_text(s: f64) -> String {
    let a = s.abs();
    if a >= 60.0 {
        format!("{}:{:04.1}", (a / 60.0).floor() as i64, a % 60.0)
    } else {
        format!("{a:.1} s")
    }
}

/// Play the video's sound with playback, from the cursor, while the pane is shown. Returns
/// the sound's time (the plots' timeline) when it plays in step, for playback to follow.
/// Called once a frame, before playback moves the cursor.
pub fn sound_tick(ctx: &egui::Context, st: &mut crate::state::AppState) -> Option<f64> {
    let shown = ctx.cumulative_frame_nr() <= st.video.drawn + 2;
    let live = st.current_log().is_none_or(|l| l.is_live());
    let info = st.video.player.as_ref().and_then(|p| p.info());
    let (Some(info), Some(path)) = (info, st.video.player.as_ref().map(|p| p.path.clone())) else {
        // No video: the device let go.
        st.video.sound = None;
        return None;
    };
    let s = st.settings.video_sound;
    let speed = st.playback.speed;
    let vt = st.shared.cursor_t.map(|t| st.to_log_time(t) - st.video.start);
    // Forward only: a sound backward is noise.
    let wanted = st.playback.playing
        && !st.playback.reverse
        && shown
        && !live
        && s.on
        && info.audio
        && !st.video.syncing
        && sound::SPEEDS.contains(&speed)
        && vt.is_some_and(|v| v >= 0.0 && (info.duration <= 0.0 || v < info.duration));
    if !wanted {
        if let Some(p) = &mut st.video.sound {
            p.stop();
            // Stopped a while: the device let go, opened again at the next start.
            match p.release_in(std::time::Instant::now()) {
                Some(d) if d.is_zero() => st.video.sound = None,
                Some(d) => ctx.request_repaint_after(d),
                None => {}
            }
        }
        return None;
    }
    // The device failed before: tried again now that playback starts anew (headphones plugged
    // in, the sound server restarted).
    if st.video.sound.as_ref().is_some_and(|p| p.retry) {
        st.video.sound = None;
    }
    let p = st.video.sound.get_or_insert_with(sound::Sound::new);
    p.set_volume(s.volume);
    let heard = p.follow(&path, vt?, speed)?;
    Some(st.to_timeline(heard + st.video.start))
}

/// No sound: switched off, or at no volume.
pub fn muted(s: &sound::Settings) -> bool {
    !s.on || s.volume <= 0.0
}

/// The speaker before the volume: muted, or as loud as the volume.
fn speaker(s: &sound::Settings) -> &'static str {
    match s.volume {
        _ if muted(s) => "🔇",
        v if v < 0.5 => "🔉",
        _ => "🔊",
    }
}

/// A click on the speaker: muted, the sound plays (at full volume if the volume was at
/// none); else it is muted.
pub fn toggle_sound(s: &mut sound::Settings) {
    if muted(s) {
        s.on = true;
        if s.volume <= 0.0 {
            s.volume = sound::Settings::default().volume;
        }
    } else {
        s.on = false;
    }
}

/// The Sound menu's items.
fn sound_items(ui: &mut egui::Ui, s: &mut sound::Settings) {
    ui.horizontal(|ui| {
        let tip = if muted(s) { "Play the video's sound (at 2× or slower)" } else { "Mute the video's sound" };
        if ui.add(egui::Button::new(speaker(s)).frame(false)).on_hover_text(tip).clicked() {
            toggle_sound(s);
        }
        // Moving the volume plays the sound again, as on a media player.
        if ui.add(egui::Slider::new(&mut s.volume, 0.0..=1.0).show_value(false)).on_hover_text("Volume").changed() {
            s.on = true;
        }
    });
}

pub fn ui(ui: &mut egui::Ui, st: &mut crate::state::AppState) {
    use egui::RichText;
    let ctx = ui.ctx().clone();
    st.video.drawn = ctx.cumulative_frame_nr();
    // First: with no log left, this closes the last one's video.
    follow_log(&ctx, st);
    if st.logs.is_empty() {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    }
    let mut open_file = false;
    let mut close_video = false;
    let mut readable_why = None;
    ui.horizontal_wrapped(|ui| {
        open_file = ui
            .button("Open video…")
            .on_hover_text("A recording to play alongside this log (or drop it on the window)")
            .clicked();
        if let Some(p) = &st.video.player {
            // Until the file is read as a video (or when it can't be), only Close does anything.
            let readable = p.info().is_some();
            let why =
                if p.shown().error.is_some() { "This file can't be read as a video" } else { "Reading the video…" };
            readable_why = Some((readable, why));
        }
        if let Some((readable, why)) = readable_why {
            let sync = ui
                .add_enabled(readable, egui::Button::selectable(st.video.syncing, "Sync…"))
                .on_hover_text("Line the video up with the log: find a moment in each, then sync them")
                .on_disabled_hover_text(why);
            if sync.clicked() {
                if st.video.syncing {
                    st.video.syncing = false;
                } else {
                    start_sync(st);
                }
            }
            close_video = ui.button("Close video").on_hover_text("Close it, and forget it for this log").clicked();
            crate::plot::toolbar_menu(ui, readable, "Overlay", |ui| overlay_ui::menu(ui, st))
                .on_hover_text("What is drawn over the video: the HUD, values, graphs, the track, messages, captions")
                .on_disabled_hover_text(why);
            let audio = st.video.player.as_ref().and_then(|p| p.info()).is_some_and(|i| i.audio);
            let no_sound = if readable { "This video has no sound" } else { why };
            crate::plot::toolbar_menu(ui, audio, "Sound", |ui| sound_items(ui, &mut st.settings.video_sound))
                .on_hover_text("The video's sound, played with playback")
                .on_disabled_hover_text(no_sound);
            if ui
                .add_enabled(readable, egui::Button::selectable(st.video.exporting, "Export…"))
                .on_hover_text("Save the video with its overlay drawn in, as an MP4")
                .on_disabled_hover_text(why)
                .clicked()
            {
                st.video.exporting ^= true;
            }
        }
    });
    if open_file {
        open_dialog(&ctx, st);
    }
    if close_video {
        close(st);
    }
    export_status(ui, st);
    if let Some(e) = &st.video.error {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
    if let Some(e) = st.video.sound.as_ref().and_then(|s| s.error.as_ref()).filter(|_| st.settings.video_sound.on) {
        ui.colored_label(ui.visuals().error_fg_color, format!("No sound: {e} (tried again at the next ▶)"));
    } else if st.playback.playing
        && st.settings.video_sound.on
        && (st.playback.reverse || !sound::SPEEDS.contains(&st.playback.speed))
    {
        let audio = st.video.player.as_ref().and_then(|p| p.info()).is_some_and(|i| i.audio);
        if audio {
            let why = if st.playback.reverse { "Sound plays forward only" } else { "Sound plays at 2× or slower" };
            ui.label(egui::RichText::new(why).weak());
        }
    }
    let Some(p) = st.video.player.as_ref() else {
        if st.video.error.is_none() {
            crate::dialog::note(
                ui,
                "Play a camera's recording (FPV, gimbal, a phone on the ground) alongside the log: it follows \
                 the cursor and playback. Open a video, or drop one on the window. Its start is guessed from the \
                 file's creation time; Sync… lines it up exactly. Needs FFmpeg installed.",
            );
        }
        return;
    };
    let Some(info) = p.info() else {
        // Still being read, or not a video.
        match p.shown().error.clone() {
            Some(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            None => {
                ui.spinner();
            }
        }
        return;
    };
    place(st, &info);
    // The overlay switched off while editing it (from the menu or the palette): nothing
    // would be left to edit.
    if st.video.edit.on && !st.settings.video_overlay.on {
        overlay_ui::set_editing(st, false);
    }
    export_panel(ui, st, &info);
    // Editing: the layers and the selected widget's options beside the video, or under it in
    // a pane too narrow for both side by side.
    if st.video.edit.on {
        let src = overlay::Source::of(st, &ctx);
        let contents = |ui: &mut egui::Ui, st: &mut crate::state::AppState| {
            overlay_ui::panel_header(ui, st);
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| overlay_ui::panel(ui, st, src.as_ref()));
        };
        if ui.available_width() >= 640.0 {
            egui::Panel::right("video overlay editor")
                .resizable(true)
                .default_size(280.0)
                .size_range(220.0..=480.0)
                .show(ui, |ui| contents(ui, st));
        } else {
            let h = ui.available_height();
            egui::Panel::bottom("video overlay editor below")
                .resizable(true)
                .default_size(h * 0.5)
                .size_range(120.0..=(h * 0.8).max(120.0))
                .show(ui, |ui| contents(ui, st));
        }
    }
    let name = st.video.player.as_ref().and_then(|p| p.path.file_name()).map(|n| n.to_string_lossy().into_owned());
    let frame_dt = 1.0 / info.fps;
    // The video time to show.
    let log_t = st.shared.time().map(|t| st.to_log_time(t));
    if st.video.syncing {
        sync_panel(ui, st, &info, log_t);
    }
    // After the sync panel: a start dragged there shows its frame this frame, not the next.
    let vt = if st.video.syncing { Some(st.video.sync_t) } else { log_t.map(|lt| lt - st.video.start) };
    if !st.video.syncing {
        let placed = match st.video.guess {
            Some(g) => format!("Start {}: check it with Sync…", g.describe()),
            None => "Synced".into(),
        };
        let readout = match vt {
            Some(v) if v < 0.0 => format!("Starts in {}", span_text(-v)),
            Some(v) if info.duration > 0.0 && v > info.duration => {
                format!("Ended {} ago", span_text(v - info.duration))
            }
            Some(v) => crate::util::fmt_time(v),
            None => "Place the cursor to show the video there".into(),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(readout).monospace());
            ui.label(
                RichText::new(format!(
                    "{} · {}×{} {:.3} fps · {placed}",
                    name.unwrap_or_default(),
                    info.width,
                    info.height,
                    info.fps
                ))
                .weak(),
            );
        });
    }
    let p = st.video.player.as_ref().expect("a player");
    p.seek(vt.unwrap_or(0.0));
    // The newest frame, uploaded once.
    let (frame, gen, err) = {
        let s = p.shown();
        (s.frame.clone(), s.generation, s.error.clone())
    };
    if let Some(e) = &err {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
    let Some(frame) = frame else {
        if err.is_none() {
            ui.spinner();
        }
        return;
    };
    let tex = match &mut st.video.texture {
        Some((t, g)) if *g == gen => t.clone(),
        slot => {
            let img =
                egui::ColorImage::from_rgba_unmultiplied([frame.width as usize, frame.height as usize], &frame.rgba);
            let t = match slot.take() {
                Some((mut t, _)) => {
                    t.set(img, egui::TextureOptions::LINEAR);
                    t
                }
                None => ctx.load_texture("video-frame", img, egui::TextureOptions::LINEAR),
            };
            *slot = Some((t.clone(), gen));
            t
        }
    };
    // Fitted to the pane, its shape kept; dimmed when the cursor is outside the video.
    let avail = ui.available_size();
    let aspect = frame.width as f32 / frame.height as f32;
    let size = if avail.x / avail.y.max(1.0) > aspect {
        egui::vec2(avail.y * aspect, avail.y)
    } else {
        egui::vec2(avail.x, avail.x / aspect)
    };
    let outside = vt.is_none_or(|v| v < -frame_dt || (info.duration > 0.0 && v > info.duration + frame_dt));
    let tint = if outside { egui::Color32::from_gray(90) } else { egui::Color32::WHITE };
    let area = ui
        .centered_and_justified(|ui| ui.add(egui::Image::new((tex.id(), size)).tint(tint).fit_to_exact_size(size)))
        .inner
        .rect;
    // The picture itself, centered in the space given (letterboxed): the overlay is laid out
    // on it, as in an export.
    let shown = egui::Rect::from_center_size(area.center(), size);
    st.video.shown = Some(shown);
    let editing = st.video.edit.on;
    let src = overlay::Source::of(st, &ctx);
    // With no cursor yet, editing shows the log's start, so the widgets show something.
    let lt = log_t.or_else(|| editing.then(|| st.current_log().map(|l| l.log.t_min)).flatten());
    if let (Some(src), Some(lt)) = (&src, lt) {
        src.draw(&ui.painter_at(shown), shown, &src.at(lt));
    }
    overlay_ui::field_drop(ui, shown, st);
    if editing {
        overlay_ui::edit(ui, shown, st);
        overlay_ui::script_window(&ctx, st);
    }
    overlay_ui::track_changes(&ctx, st);
}

/// An export under way, or waiting for the overlay's values: its progress, and Cancel.
fn export_status(ui: &mut egui::Ui, st: &mut crate::state::AppState) {
    let mut cancel = false;
    if let Some(w) = &st.video.waiting {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Reading the overlay's values before exporting {}…", w.plan.out.display()));
            cancel = ui.button("Cancel").clicked();
        });
        if cancel {
            st.video.waiting = None;
        }
        return;
    }
    let Some(job) = &st.video.job else { return };
    if job.result().is_some() {
        return;
    }
    let (done, total) = (job.done(), job.total.max(1));
    let f = done as f32 / total as f32;
    let text = if done >= total {
        format!("Finishing {}…", job.out.display())
    } else {
        format!("Exporting {}… {:.0}%", job.out.display(), 100.0 * f)
    };
    ui.horizontal(|ui| {
        ui.add(egui::ProgressBar::new(f).text(text).desired_width(ui.available_width() - 80.0));
        cancel = ui.button("Cancel").on_hover_text("Stop, and delete what was written").clicked();
    });
    if cancel {
        job.cancel();
    }
}

/// Every frame, whether the Video pane is shown or not: start an export once the overlay's
/// values are read, and say how a finished one went.
pub fn export_tick(ctx: &egui::Context, st: &mut crate::state::AppState) {
    if let Some((log, plot)) = st.video.waiting.as_ref().map(|w| (w.log, w.plot)) {
        match overlay::Source::for_log(st, ctx, log, plot) {
            Some(src) if src.pending == 0 => {
                let w = st.video.waiting.take().expect("waiting");
                let c = ctx.clone();
                st.video.job = Some(export::start(w.plan, src, w.start, move || c.request_repaint()));
            }
            Some(_) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
            None => {
                st.video.waiting = None;
                st.notices.push(("Video export: the log was closed".into(), true));
            }
        }
    }
    if let Some(r) = st.video.job.as_ref().and_then(|j| j.result()) {
        let out = st.video.job.take().expect("a job").out.display().to_string();
        match r {
            Ok(()) => st.notices.push((format!("Video exported: {out}"), false)),
            Err(e) if e == "Cancelled" => {}
            Err(e) => st.notices.push((format!("Video export: {e}"), true)),
        }
    }
}

/// A short status for the status bar while an export runs, clicked to show the pane.
pub fn export_badge(st: &crate::state::AppState) -> Option<String> {
    if st.video.waiting.is_some() {
        return Some("Video export: reading values…".into());
    }
    let j = st.video.job.as_ref().filter(|j| j.result().is_none())?;
    let (done, total) = (j.done(), j.total.max(1));
    Some(if done >= total {
        "Video export: finishing…".into()
    } else {
        format!("Video export {:.0}%", 100.0 * done as f64 / total as f64)
    })
}

/// The export's choices, and its progress once started.
fn export_panel(ui: &mut egui::Ui, st: &mut crate::state::AppState, info: &VideoInfo) {
    use export::{Quality, Range, Size};
    if st.video.job.is_some() || st.video.waiting.is_some() {
        return;
    }
    if !st.video.exporting {
        return;
    }
    let plots = plots_range(st);
    let o = &st.settings.video_overlay;
    let drawn = o.on && (o.hud || o.widgets.iter().any(|w| w.shown));
    let held = if o.on { overlay_ui::unallowed(st, &o.widgets, false) } else { 0 };
    let s = &mut st.settings.video_export;
    if plots.is_none() && s.range == Range::Plots {
        s.range = Range::Whole;
    }
    let mut go = false;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Range");
            ui.radio_value(&mut s.range, Range::Whole, "Whole video");
            ui.add_enabled_ui(plots.is_some(), |ui| {
                ui.radio_value(&mut s.range, Range::Plots, "The plots' time range")
                    .on_disabled_hover_text("The plots show none of the video");
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Size");
            for z in Size::ALL {
                let (w, h) = export::out_size(info.width, info.height, z);
                ui.radio_value(&mut s.size, z, z.label()).on_hover_text(format!("{w}×{h}"));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Quality");
            for q in Quality::ALL {
                ui.radio_value(&mut s.quality, q, q.label());
            }
            ui.checkbox(&mut s.sound, "Sound").on_hover_text("Keep the video's sound");
        });
        ui.horizontal_wrapped(|ui| {
            go = ui.button("Export video…").on_hover_text("Choose where to save it, then export").clicked();
            let note = if drawn {
                "The overlay is drawn as the pane shows it (Overlay menu)."
            } else {
                "The overlay draws nothing (Overlay menu): the export is the video alone, cut to the range."
            };
            ui.label(egui::RichText::new(note).weak());
        });
        if held > 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "The overlay has a script you haven't allowed to run: a message is drawn in its place. Allow it, or \
                 hide or delete the widget (Edit layout).",
            );
        }
    });
    if go {
        start_export(ui.ctx(), st, info);
    }
}

/// The plots' time range as video time, where it overlaps the video.
fn plots_range(st: &crate::state::AppState) -> Option<(f64, f64)> {
    let (a, b) = st.shared.view_x?;
    let (a, b) = (st.to_log_time(a) - st.video.start, st.to_log_time(b) - st.video.start);
    let d = st.video.player.as_ref()?.info()?.duration;
    (b > 0.0 && (d <= 0.0 || a < d)).then_some((a, b))
}

/// Ask where to save the export, and start it.
pub fn start_export(ctx: &egui::Context, st: &mut crate::state::AppState, info: &VideoInfo) {
    let Some(video) = st.video.player.as_ref().map(|p| p.path.clone()) else { return };
    let s = st.settings.video_export;
    let range = match s.range {
        export::Range::Plots => plots_range(st),
        export::Range::Whole => None,
    }
    .unwrap_or((0.0, info.duration));
    let stem = video.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let Some(out) = crate::plot_export::save_dialog(&format!("{stem} overlay"), "MP4 video", "mp4") else { return };
    let plan = match export::plan(&video, &out, info, range, s) {
        Ok(p) => p,
        Err(e) => {
            st.notices.push((format!("Video export: {e}"), true));
            return;
        }
    };
    // Started by `export_tick` once the overlay's values are read.
    let Some(log) = st.current_log().map(|l| l.id) else { return };
    st.video.waiting = Some(Waiting { plan, log, start: st.video.start, plot: st.shared.active_plot });
    st.video.exporting = false;
    export_tick(ctx, st);
}

/// Syncing: step the video on its own to a moment that also shows in the log (takeoff, a
/// flip, a camera trigger), place the log's cursor on it, then sync.
fn sync_panel(ui: &mut egui::Ui, st: &mut crate::state::AppState, info: &VideoInfo, log_t: Option<f64>) {
    let fd = 1.0 / info.fps;
    let v = &mut st.video;
    crate::dialog::note(
        ui,
        "Step the video to a moment you can also find in the log (takeoff, a quick roll, a camera \
         trigger). Click that moment on a plot, then press Sync.",
    );
    ui.horizontal_wrapped(|ui| {
        for (label, d, tip) in [
            ("−1 s", -1.0, "Back one second"),
            ("◀ frame", -fd, "Back one frame"),
            ("frame ▶", fd, "On one frame"),
            ("+1 s", 1.0, "On one second"),
        ] {
            if ui.button(label).on_hover_text(tip).clicked() {
                // Within the video, when its length is known.
                let end = if info.duration > 0.0 { (info.duration - fd).max(0.0) } else { f64::INFINITY };
                v.sync_t = (v.sync_t + d).clamp(0.0, end);
            }
        }
        ui.label(egui::RichText::new(crate::util::fmt_time(v.sync_t)).monospace());
    });
    if info.duration > 0.0 {
        ui.add(
            egui::Slider::new(&mut v.sync_t, 0.0..=(info.duration - fd).max(0.0)).show_value(false).smart_aim(false),
        );
    }
    let mut done = false;
    let mut start = v.start;
    ui.horizontal_wrapped(|ui| {
        let sync = ui
            .add_enabled(log_t.is_some(), egui::Button::new("Sync: this frame is at the cursor"))
            .on_disabled_hover_text("Click the same moment on a plot first");
        if sync.clicked() {
            if let Some(lt) = log_t {
                // The frame shown, not the slider's time within it.
                start = lt - frame_start(info, v.sync_t);
                done = true;
            }
        }
        ui.label("or the video starts at log time");
        let r = ui
            .add(egui::DragValue::new(&mut start).speed(fd).suffix(" s").max_decimals(3))
            .on_hover_text("Drag or type: the video shows the frame this puts at the cursor. Enter syncs");
        // Enter on a typed value. A drag, or a click elsewhere (on a plot, to move the
        // cursor), leaves syncing open to check the frame.
        done |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    });
    let moved = (start - v.start).abs() > 1e-9;
    if moved {
        // Show the frame the new start puts at the cursor.
        if let Some(lt) = log_t {
            let end = if info.duration > 0.0 { (info.duration - fd).max(0.0) } else { f64::INFINITY };
            v.sync_t = (lt - start).clamp(0.0, end);
        }
    }
    if moved || done {
        v.start = start;
        v.guess = None;
        if done {
            v.syncing = false;
        }
        let video = v.player.as_ref().map(|p| p.path.clone());
        if let (Some(lp), Some(video)) = (log_path(st), video) {
            let key = log_key(st);
            remember(st, VideoLink { log: lp, key, video, start, synced: true });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The speaker's click does what its look says: at no volume it shows muted, and a
    /// click plays the sound (at full volume), not mutes it.
    #[test]
    fn the_speaker_at_no_volume_unmutes() {
        let mut s = sound::Settings { on: true, volume: 0.0 };
        assert_eq!(speaker(&s), "🔇");
        toggle_sound(&mut s);
        assert_eq!((s.on, s.volume), (true, 1.0));
        toggle_sound(&mut s);
        assert_eq!((s.on, s.volume, speaker(&s)), (false, 1.0, "🔇"));
        s.volume = 0.3;
        toggle_sound(&mut s);
        assert_eq!((s.on, s.volume, speaker(&s)), (true, 0.3, "🔉"));
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("strake-video-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The frame at a time is the same whether reached by a seek or by reading on from
    /// earlier (the two ways the worker gets there), and frames differ from each other.
    #[test]
    fn seeking_and_reading_on_give_the_same_frames() {
        let d = dir("frames");
        let Some(v) = test_video(&d) else {
            eprintln!("ffmpeg not found: video decoding not tested");
            return;
        };
        let info = probe(&v).unwrap();
        assert_eq!((info.width, info.height, info.fps, info.codec.as_str()), (320, 180, 10.0, "h264"));
        assert!((info.duration - 4.0).abs() < 0.05, "{}", info.duration);
        assert_eq!(info.created, Some(1_797_681_600.0));
        let size = decode_size(&info);
        let mut on = Stream::open(&v, 0.0, info.fps, size).unwrap();
        let frames: Vec<Frame> = std::iter::from_fn(|| on.next().unwrap()).collect();
        assert_eq!(frames.len(), 40);
        for k in [0usize, 1, 14, 15, 16, 27, 39] {
            let mut s = Stream::open(&v, k as f64 / 10.0, info.fps, size).unwrap();
            let f = s.next().unwrap().unwrap();
            assert!((f.t - frames[k].t).abs() < 1e-9);
            assert!(f.rgba == frames[k].rgba, "frame {k}: a seek lands on the same frame");
        }
        assert!(frames[0].rgba != frames[1].rgba);
        // A frame's buffer given back is read into again: the same memory, the right frame.
        let mut s = Stream::open(&v, 0.0, info.fps, size).unwrap();
        let f0 = s.next().unwrap().unwrap();
        let at = f0.rgba.as_ptr();
        s.give_back(f0.rgba);
        let f1 = s.next().unwrap().unwrap();
        assert_eq!(f1.rgba.as_ptr(), at, "read into the buffer given back");
        assert!(f1.rgba == frames[1].rgba);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The player shows the frame for each time asked: the last one starting at or before
    /// it, clamped to the video.
    #[test]
    fn the_player_shows_the_frame_at_each_time() {
        let d = dir("player");
        let Some(v) = test_video(&d) else {
            eprintln!("ffmpeg not found: video playback not tested");
            return;
        };
        let p = Player::open(&v, || {}).unwrap();
        let wait = |want: f64| {
            for _ in 0..400 {
                if let Some(f) = &p.shown().frame {
                    if (f.t - want).abs() < 1e-6 {
                        return f.clone();
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("no frame at {want}: {:?}", p.shown().error);
        };
        // Forward in small steps (reading on), a jump back (a new stream), and past the end.
        for (ask, want) in [(0.0, 0.0), (0.26, 0.2), (0.31, 0.3), (2.0, 2.0), (0.55, 0.5), (9.0, 3.9), (-1.0, 0.0)] {
            p.seek(ask);
            wait(want);
        }
        assert!(p.shown().error.is_none());
        drop(p);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A damaged video: ffmpeg's many error messages are read as they come, so it never
    /// stops on a full pipe, and the stream comes to an end.
    #[test]
    fn a_damaged_video_ends_rather_than_hanging() {
        let d = dir("damaged");
        // Long enough that its errors (some 200 kB) overflow a pipe (64 kB on Linux).
        let v = d.join("long.mp4");
        let made = tool("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x180:rate=10:duration=60")
            .args(["-c:v", "libx264", "-g", "15", "-pix_fmt", "yuv420p"])
            // Its index first, so the garbage below leaves it readable.
            .args(["-movflags", "+faststart"])
            .arg(&v)
            .stdin(Stdio::null())
            .status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("ffmpeg not found: damaged video not tested");
            return;
        }
        let mut b = std::fs::read(&v).unwrap();
        // Garbage over most of the frames (the header at the start is kept).
        let n = b.len();
        for (i, x) in b[n / 10..n - 2000].iter_mut().enumerate() {
            *x = (i * 7919 % 251) as u8;
        }
        let bad = d.join("bad.mp4");
        std::fs::write(&bad, &b).unwrap();
        let info = probe(&bad).unwrap();
        let mut s = Stream::open(&bad, 0.0, info.fps, decode_size(&info)).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut frames = 0;
            while let Ok(Some(_)) = s.read_next() {
                frames += 1;
            }
            let _ = tx.send(frames);
        });
        rx.recv_timeout(Duration::from_secs(60)).expect("the stream ends");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A video with a cover picture plays the video's frames, not the picture.
    #[test]
    fn a_cover_picture_is_not_the_video() {
        let d = dir("cover");
        let Some(v) = test_video(&d) else {
            eprintln!("ffmpeg not found: cover picture not tested");
            return;
        };
        let (cover, with) = (d.join("cover.png"), d.join("with-cover.mp4"));
        let run = |args: &[&str]| {
            let s = tool("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(args)
                .stdin(Stdio::null())
                .status();
            assert!(s.is_ok_and(|s| s.success()), "{args:?}");
        };
        run(&["-f", "lavfi", "-i", "color=red:size=64x64", "-frames:v", "1", cover.to_str().unwrap()]);
        let (v, c, w) = (v.to_str().unwrap(), cover.to_str().unwrap(), with.to_str().unwrap());
        run(&["-i", c, "-i", v, "-map", "0", "-map", "1:v", "-c", "copy", "-disposition:v:0", "attached_pic", w]);
        let info = probe(&with).unwrap();
        assert_eq!((info.width, info.height), (320, 180));
        let mut s = Stream::open(&with, 0.0, info.fps, decode_size(&info)).unwrap();
        let mut frames = 0;
        while let Ok(Some(_)) = s.read_next() {
            frames += 1;
        }
        assert_eq!(frames, 40, "the video's frames");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A file that doesn't say its length (written as a stream) has it measured.
    #[test]
    fn a_length_not_given_is_measured() {
        let d = dir("nolength");
        let Some(v) = test_video(&d) else {
            eprintln!("ffmpeg not found: not tested");
            return;
        };
        let p = d.join("stream.mkv");
        let ok = tool("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&v)
            .args(["-c", "copy", "-f", "matroska", "-"])
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&p).unwrap())
            .status();
        assert!(ok.is_ok_and(|s| s.success()));
        let info = probe(&p).unwrap();
        assert!((info.duration - 4.0).abs() < 0.02, "{}", info.duration);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A video cut short, asked for a time past what is left of it before any frame was
    /// shown, says there is no picture; an earlier time then shows one.
    #[test]
    fn a_time_with_no_picture_says_so() {
        let d = dir("cutshort");
        let Some(v) = test_video(&d) else {
            eprintln!("ffmpeg not found: not tested");
            return;
        };
        // Its index first, then cut in the middle of the frames.
        let p = d.join("cut.mp4");
        let ok = tool("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(&v)
            .args(["-c", "copy", "-movflags", "+faststart"])
            .arg(&p)
            .stdin(Stdio::null())
            .status();
        assert!(ok.is_ok_and(|s| s.success()));
        let b = std::fs::read(&p).unwrap();
        std::fs::write(&p, &b[..b.len() / 2]).unwrap();
        let player = Player::open(&p, || {}).unwrap();
        let wait = |what: &str, done: &dyn Fn(&Shown) -> bool| {
            for _ in 0..1000 {
                if done(&player.shown()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("{what}: {:?}", player.shown().error);
        };
        player.seek(3.9);
        wait("says there is none", &|s| s.error.is_some());
        assert!(player.shown().frame.is_none());
        player.seek(0.5);
        wait("an earlier frame", &|s| s.frame.is_some() && s.error.is_none());
        drop(player);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The details are read on the player's thread: a file that isn't a video says so there.
    #[test]
    fn a_file_that_isnt_a_video_says_so() {
        let d = dir("notvideo");
        if tool("ffprobe").arg("-version").output().is_err() {
            eprintln!("ffprobe not found: not tested");
            return;
        }
        let f = d.join("x.mp4");
        std::fs::write(&f, b"not a video at all").unwrap();
        let p = Player::open(&f, || {}).unwrap();
        for _ in 0..500 {
            if p.shown().error.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(p.info().is_none());
        assert!(p.shown().error.as_deref().is_some_and(|e| e.starts_with("not a video")), "{:?}", p.shown().error);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_frame_shown_at_a_time() {
        let i = VideoInfo {
            width: 2,
            height: 2,
            fps: 10.0,
            duration: 4.0,
            created: None,
            codec: String::new(),
            audio: false,
        };
        assert_eq!(frame_start(&i, 1.25), 1.2);
        assert_eq!(frame_start(&i, -1.0), 0.0);
        assert_eq!(frame_start(&i, 9.0), 3.9);
        // A length not known: not held at the start.
        assert_eq!(frame_start(&VideoInfo { duration: 0.0, ..i.clone() }, 9.0), 9.0);
        assert_eq!(decode_size(&VideoInfo { width: 1, height: 1, ..i }), (2, 2));
    }

    #[test]
    fn creation_time_is_read_the_way_that_fits_the_log() {
        let info = |created| VideoInfo {
            width: 1920,
            height: 1080,
            fps: 30.0,
            duration: 300.0,
            created,
            codec: "h264".into(),
            audio: false,
        };
        // The log: 0..1200 s from UTC 1_766_000_000.
        let (span, utc) = ((0.0, 1200.0), Some(1_766_000_000.0));
        assert_eq!(guess_start(&info(Some(1_766_000_100.0)), span, utc, 3600.0), (100.0, Guess::UtcStart));
        // Written at the end, after the log: read as its end.
        assert_eq!(guess_start(&info(Some(1_766_001_400.0)), span, utc, 0.0), (1100.0, Guess::UtcEnd));
        // A camera on local time an hour ahead (UTC+1).
        assert_eq!(guess_start(&info(Some(1_766_003_700.0)), span, utc, 3600.0), (100.0, Guess::LocalStart));
        // Nothing fits, or nothing to go on: the log's start.
        assert_eq!(guess_start(&info(Some(1_700_000_000.0)), span, utc, 0.0), (0.0, Guess::LogStart));
        assert_eq!(guess_start(&info(None), span, utc, 0.0), (0.0, Guess::LogStart));
        assert_eq!(guess_start(&info(Some(1.8e9)), span, None, 0.0), (0.0, Guess::LogStart));
    }

    #[test]
    fn probe_output_is_read_with_rotation_and_odd_rates() {
        let json = r#"{"streams":[{"codec_type":"audio","codec_name":"aac"},
            {"codec_type":"video","codec_name":"mjpeg","width":300,"height":300,"disposition":{"attached_pic":1}},
            {"codec_type":"video","codec_name":"hevc","width":1920,"height":1080,
            "avg_frame_rate":"30000/1001","r_frame_rate":"30/1",
            "side_data_list":[{"rotation":-90}]}],
            "format":{"duration":"12.5","tags":{"creation_time":"2026-12-19T12:00:00.000000Z"}}}"#;
        let i = parse_probe(json).unwrap();
        assert_eq!((i.width, i.height), (1080, 1920), "turned upright");
        assert!((i.fps - 29.97).abs() < 0.01);
        assert_eq!((i.duration, i.created, i.codec.as_str(), i.audio), (12.5, Some(1_797_681_600.0), "hevc", true));
        let no_time = r#"{"streams":[{"codec_type":"video","width":640,"height":480,"avg_frame_rate":"0/0","r_frame_rate":"25/1",
            "tags":{"creation_time":"1970-01-01T00:00:00Z"}}],"format":{}}"#;
        let i = parse_probe(no_time).unwrap();
        assert_eq!((i.fps, i.created, i.audio), (25.0, None, false));
        assert!(parse_probe(r#"{"streams":[],"format":{}}"#).is_err());
        // An average rate that makes no sense gives way to the other one.
        let odd = r#"{"streams":[{"codec_type":"video","width":64,"height":48,"avg_frame_rate":"90000/1",
            "r_frame_rate":"25/1"}],"format":{}}"#;
        assert_eq!(parse_probe(odd).unwrap().fps, 25.0);
        // A duration that makes no sense is taken as unknown.
        for d in ["-3.0", "nan", "inf"] {
            let j = format!(
                r#"{{"streams":[{{"codec_type":"video","width":64,"height":48}}],"format":{{"duration":"{d}"}}}}"#
            );
            assert_eq!(parse_probe(&j).unwrap().duration, 0.0, "{d}");
        }
        assert_eq!(decode_size(&VideoInfo { width: 3840, height: 2160, ..i.clone() }), (1280, 720));
        assert_eq!(decode_size(&VideoInfo { width: 2160, height: 3840, ..i.clone() }), (720, 1280), "portrait");
        assert_eq!(decode_size(&VideoInfo { width: 640, height: 481, ..i.clone() }), (640, 480));
    }

    /// A file's name is only a name: with a colon (a camera's time), or starting with `-`.
    #[test]
    fn a_video_is_found_by_the_flight_or_else_by_the_file() {
        use crate::notes::FlightKey;
        let flight = |boot| FlightKey::Flight { ident: 7, boot };
        let k = VideoLink {
            log: PathBuf::from("a.bin"),
            key: Some(flight(1000.0)),
            video: PathBuf::from("v.mp4"),
            start: 12.0,
            synced: true,
        };
        // A slice or a copy: another file, the same flight (boot times a little apart).
        assert!(is_for(&k, Path::new("slice.bin"), Some(&flight(1000.5))));
        // Another flight in the same file name (a card reused): not this video.
        assert!(!is_for(&k, Path::new("a.bin"), Some(&flight(5000.0))));
        // The flight unknown on either side: by the file.
        assert!(is_for(&k, Path::new("a.bin"), None));
        assert!(!is_for(&k, Path::new("b.bin"), None));
        let old = VideoLink { key: None, ..k };
        assert!(is_for(&old, Path::new("a.bin"), Some(&flight(1000.0))));
    }

    #[test]
    fn odd_file_names_are_files() {
        let d = dir("names");
        let Some(v) = test_video(&d) else {
            eprintln!("ffmpeg not found: video decoding not tested");
            return;
        };
        let mut names = vec!["-y.mp4", "a b.mp4"];
        if cfg!(unix) {
            names.push("12:00:00.mp4");
        }
        for n in names {
            let p = d.join(n);
            std::fs::copy(&v, &p).unwrap();
            let info = probe(&p).unwrap_or_else(|e| panic!("{n}: {e}"));
            assert_eq!(info.width, 320, "{n}");
            let mut s = Stream::open(&p, 1.0, info.fps, decode_size(&info)).unwrap();
            assert!(s.next().unwrap().is_some(), "{n}: a frame");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
