//! The video's sound, played in step with playback.
//!
//! `ffmpeg` decodes the sound from the cursor's time, sped up or slowed down with its
//! `atempo` filter (pitch kept), as 32-bit float stereo at the output device's rate, into a
//! buffer the device drains. While it plays, playback takes its time from the sound: the
//! samples the device has played (less its latency) say where the video is, so the two
//! can't drift apart. A cursor moved by hand (a click, a jump over time the filter hides)
//! starts the sound again from there.

use super::{input, tool};
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Speeds the sound plays at; faster or slower, playback is silent.
pub const SPEEDS: std::ops::RangeInclusive<f64> = 0.25..=2.0;

/// Seconds of sound decoded ahead of the device.
const AHEAD: f64 = 0.5;

/// Seconds a start may take to be heard (ffmpeg starting, the device's latency) before
/// playback goes on without the sound.
const STARTING: f64 = 2.0;

/// How long the sound may be stopped (paused, the pane hidden, a speed it can't play)
/// before the device is let go: a sound server then shows Strake idle, and a backend that
/// can't pause stops playing silence. Opened again at the next start, as at the first.
pub const RELEASE: Duration = Duration::from_secs(5);

/// The sound's choices, remembered.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub on: bool,
    /// 0 to 1.
    pub volume: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { on: true, volume: 1.0 }
    }
}

/// `ffmpeg`'s filter for playing at `speed`: `atempo` takes 0.5 to 2 (more or less is
/// two of them).
pub fn tempo_filter(speed: f64) -> String {
    if speed < 0.5 {
        format!("atempo=0.5,atempo={:.6}", speed / 0.5)
    } else {
        format!("atempo={speed:.6}")
    }
}

/// What the decoder and the device share.
struct Shared {
    /// Samples, interleaved stereo, waiting to be played.
    buf: Mutex<VecDeque<f32>>,
    /// Stereo frames played since the current start.
    played: AtomicU64,
    /// The device's latency, frames.
    latency: AtomicU64,
    /// Volume, as f32 bits.
    volume: AtomicU32,
    /// Counts starts: a decoder of an older one stops.
    generation: AtomicU64,
    /// The decoder of the current start reached the end of the sound.
    ended: AtomicBool,
    rate: AtomicU32,
}

impl Shared {
    fn new(rate: u32) -> Shared {
        Shared {
            buf: Mutex::new(VecDeque::new()),
            played: AtomicU64::new(0),
            latency: AtomicU64::new(0),
            volume: AtomicU32::new(1f32.to_bits()),
            generation: AtomicU64::new(0),
            ended: AtomicBool::new(false),
            rate: AtomicU32::new(rate),
        }
    }

    /// Fill `out` (`channels` interleaved) from the buffer, silence where it runs short.
    fn drain(&self, out: &mut [f32], channels: usize) {
        let vol = f32::from_bits(self.volume.load(Ordering::Relaxed));
        let mut frames = 0u64;
        // Never wait on the decoder in the device's callback: silence this once instead.
        let Ok(mut buf) = self.buf.try_lock() else {
            out.fill(0.0);
            return;
        };
        for f in out.chunks_mut(channels.max(1)) {
            if buf.len() < 2 {
                f.fill(0.0);
                continue;
            }
            let (l, r) = (buf.pop_front().unwrap_or(0.0) * vol, buf.pop_front().unwrap_or(0.0) * vol);
            match f.len() {
                1 => f[0] = (l + r) / 2.0,
                _ => {
                    f[0] = l;
                    f[1] = r;
                    f[2..].fill(0.0);
                }
            }
            frames += 1;
        }
        self.played.fetch_add(frames, Ordering::Relaxed);
    }
}

/// The current start: where, and at what speed.
#[derive(Clone, Debug, PartialEq)]
struct Start {
    path: PathBuf,
    /// Video time of the first sample.
    from: f64,
    speed: f64,
    /// When it was asked for.
    at: Instant,
    /// Nothing was heard in [`STARTING`] seconds: playback goes on silent, the sound not
    /// started again until playback is.
    stalled: bool,
}

/// What the device thread is told.
enum Command {
    /// Run the stream (a start), or pause it (stopped: no callbacks writing silence).
    Run(bool),
}

/// The output device, being opened or open.
enum Device {
    /// Opened on its own thread, so a slow sound server never holds up the window.
    Opening(Receiver<Result<(), String>>, Sender<Command>),
    Open(Sender<Command>),
}

/// The sound player: the output device, on a thread of its own (some systems' streams
/// can't be passed between threads), and the decoder of the current start.
pub struct Sound {
    shared: Arc<Shared>,
    start: Option<Start>,
    /// Where the sound ended, video time, once it has.
    ended_at: Option<f64>,
    pub error: Option<String>,
    /// It failed and playback has stopped since: a new one is made at the next start. Until
    /// then this one stays, for its error to be read.
    pub retry: bool,
    /// Dropped with the player: the device thread then stops. None in tests.
    device: Option<Device>,
    /// Stopped since then (None while it plays, or before it first has).
    stopped: Option<Instant>,
}

impl Sound {
    /// Open the default output device, on a thread of its own: [`Sound::follow`] starts
    /// the sound once it is open.
    pub fn new() -> Sound {
        let shared = Arc::new(Shared::new(48_000));
        let (tx, rx) = std::sync::mpsc::channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let s = shared.clone();
        let spawned = std::thread::Builder::new().name("video-sound".into()).spawn(move || device(s, rx, ready_tx));
        let (device, error) = match spawned {
            Err(e) => (None, Some(e.to_string())),
            Ok(_) => (Some(Device::Opening(ready_rx, tx)), None),
        };
        Sound { shared, start: None, ended_at: None, error, retry: false, device, stopped: None }
    }

    /// A player without a device, drained by hand (tests).
    #[cfg(test)]
    fn without_device(rate: u32) -> Sound {
        Sound {
            shared: Arc::new(Shared::new(rate)),
            start: None,
            ended_at: None,
            error: None,
            retry: false,
            device: None,
            stopped: None,
        }
    }

    /// Whether the device is ready for sound (always, without one), once it has answered.
    fn ready(&mut self) -> bool {
        if let Some(Device::Opening(rx, tx)) = &self.device {
            match rx.try_recv() {
                Ok(Ok(())) => self.device = Some(Device::Open(tx.clone())),
                Ok(Err(e)) => {
                    self.error = Some(e);
                    self.device = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.error = Some("the sound device didn't answer".into());
                    self.device = None;
                }
            }
        }
        self.error.is_none()
    }

    /// Run or pause the device's stream.
    fn run(&self, on: bool) {
        if let Some(Device::Open(tx)) = &self.device {
            let _ = tx.send(Command::Run(on));
        }
    }

    pub fn set_volume(&self, v: f32) {
        self.shared.volume.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Play `path`'s sound from video time `from` at `speed`.
    pub fn play(&mut self, path: &Path, from: f64, speed: f64) {
        let g = self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut buf = self.shared.buf.lock().unwrap_or_else(|e| e.into_inner());
            buf.clear();
            self.shared.played.store(0, Ordering::SeqCst);
        }
        self.shared.ended.store(false, Ordering::SeqCst);
        self.ended_at = None;
        self.stopped = None;
        let start = Start { path: path.to_path_buf(), from, speed, at: Instant::now(), stalled: false };
        self.start = Some(start.clone());
        self.run(true);
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new().name("video-sound-decode".into()).spawn(move || {
            decode(&start, &shared, g);
        });
    }

    pub fn stop(&mut self) {
        self.retry = self.error.is_some();
        self.stopped.get_or_insert_with(Instant::now);
        if self.start.take().is_some() {
            self.silence();
        }
    }

    /// How long until the device may be let go ([`RELEASE`]), once stopped; zero once it
    /// may. None while it plays, and with a failure (its message stays to be read).
    pub fn release_in(&self, now: Instant) -> Option<Duration> {
        let since = now.saturating_duration_since(self.stopped.filter(|_| self.error.is_none())?);
        Some(RELEASE.saturating_sub(since))
    }

    /// The current start's decoder stopped, what it decoded dropped, and the device paused.
    fn silence(&self) {
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        self.shared.buf.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.run(false);
    }

    /// Whether it plays `path` at `speed`.
    fn plays(&self, path: &Path, speed: f64) -> bool {
        self.start.as_ref().is_some_and(|s| s.path == path && s.speed == speed)
    }

    /// Video time at the sound being heard now: the start, plus what the device has played
    /// less what is still in it, and whether any of it has been heard yet. None once the
    /// sound has ended.
    fn position(&mut self) -> Option<(f64, bool)> {
        let s = self.start.as_ref()?;
        let rate = self.shared.rate.load(Ordering::Relaxed).max(1) as f64;
        let played = self.shared.played.load(Ordering::Relaxed);
        let heard = played.saturating_sub(self.shared.latency.load(Ordering::Relaxed));
        let at = s.from + heard as f64 / rate * s.speed;
        if self.shared.ended.load(Ordering::Relaxed) && self.shared.buf.lock().map(|b| b.is_empty()).unwrap_or(false) {
            self.ended_at.get_or_insert(at);
            return None;
        }
        Some((at, heard > 0))
    }

    /// Keep the sound at video time `vt` (where playback's cursor is) at `speed`: started
    /// there if it isn't playing, or has strayed from it. Returns the sound's time, for
    /// playback to follow, when it plays in step.
    ///
    /// A start holds playback where it is until its sound is heard (ffmpeg starting and the
    /// device's latency take a moment), so the two set off together; one not heard within
    /// [`STARTING`] seconds lets playback go on silent.
    pub fn follow(&mut self, path: &Path, vt: f64, speed: f64) -> Option<f64> {
        if !self.ready() {
            return None;
        }
        if self.plays(path, speed) {
            if self.start.as_ref().is_some_and(|s| s.stalled) {
                return None;
            }
            match self.position() {
                // Past the end of the sound (shorter than the video): silent, not started
                // again unless the cursor goes back before it.
                None => {
                    if self.ended_at.is_some_and(|e| vt < e - 0.5) {
                        self.play(path, vt, speed);
                        return Some(vt);
                    }
                    return None;
                }
                Some((p, true)) if (p - vt).abs() < 0.3 => return Some(p),
                Some((p, false)) if (p - vt).abs() < 0.3 => {
                    let s = self.start.as_mut().expect("plays");
                    if s.at.elapsed().as_secs_f64() < STARTING {
                        return Some(p);
                    }
                    s.stalled = true;
                    // Its decoder stopped and the device paused: sound that came later
                    // would play out of step with playback going on without it.
                    self.silence();
                    return None;
                }
                Some(_) => {}
            }
        }
        self.play(path, vt, speed);
        Some(vt)
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Decode `s` into the buffer until a newer start (or a stop), or the end of the sound.
fn decode(s: &Start, shared: &Shared, g: u64) {
    let rate = shared.rate.load(Ordering::Relaxed);
    let current = || shared.generation.load(Ordering::SeqCst) == g;
    let child = tool("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(["-ss", &format!("{:.6}", s.from.max(0.0))])
        .args(input(&s.path))
        .args(["-vn", "-sn", "-dn", "-map", "0:a:0"])
        .args(["-af", &tempo_filter(s.speed)])
        .args(["-ac", "2", "-ar", &rate.to_string(), "-f", "f32le", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        shared.ended.store(true, Ordering::SeqCst);
        return;
    };
    let mut out = child.stdout.take().expect("piped");
    let ahead = (AHEAD * rate as f64 * 2.0) as usize;
    let mut chunk = vec![0u8; 16 << 10];
    let mut carry: Vec<u8> = Vec::new();
    while current() {
        let waiting = shared.buf.lock().map(|b| b.len()).unwrap_or(0);
        if waiting > ahead {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        let n = match out.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        carry.extend_from_slice(&chunk[..n]);
        let whole = carry.len() / 4 * 4;
        let mut buf = shared.buf.lock().unwrap_or_else(|e| e.into_inner());
        if !current() {
            break;
        }
        buf.extend(carry[..whole].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)));
        carry.drain(..whole);
    }
    if current() {
        shared.ended.store(true, Ordering::SeqCst);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The output device's thread: its stream lives here until the player is dropped.
fn device(shared: Arc<Shared>, commands: Receiver<Command>, ready: Sender<Result<(), String>>) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let open = || -> Result<cpal::Stream, String> {
        let host = cpal::default_host();
        let dev = host.default_output_device().ok_or("no sound output device")?;
        let config = dev.default_output_config().map_err(|e| e.to_string())?;
        shared.rate.store(config.sample_rate(), Ordering::SeqCst);
        let format = config.sample_format();
        let config: cpal::StreamConfig = config.into();
        let channels = config.channels as usize;
        let err = |e| eprintln!("sound: {e}");
        let latency = |sh: &Shared, info: &cpal::OutputCallbackInfo| {
            let ts = info.timestamp();
            let d = ts.playback.duration_since(ts.callback);
            sh.latency.store((d.as_secs_f64() * sh.rate.load(Ordering::Relaxed) as f64) as u64, Ordering::Relaxed);
        };
        macro_rules! build {
            ($t:ty) => {{
                let sh = shared.clone();
                let mut f32s: Vec<f32> = Vec::new();
                dev.build_output_stream(
                    config.clone(),
                    move |data: &mut [$t], info: &cpal::OutputCallbackInfo| {
                        latency(&sh, info);
                        f32s.resize(data.len(), 0.0);
                        sh.drain(&mut f32s, channels);
                        for (d, s) in data.iter_mut().zip(&f32s) {
                            *d = <$t as cpal::FromSample<f32>>::from_sample_(*s);
                        }
                    },
                    err,
                    None,
                )
            }};
        }
        let stream = match format {
            cpal::SampleFormat::F32 => {
                let sh = shared.clone();
                dev.build_output_stream(
                    config,
                    move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                        latency(&sh, info);
                        sh.drain(data, channels);
                    },
                    err,
                    None,
                )
            }
            cpal::SampleFormat::I16 => build!(i16),
            cpal::SampleFormat::U16 => build!(u16),
            cpal::SampleFormat::I32 => build!(i32),
            f => return Err(format!("sound output in {f} isn't supported")),
        }
        .map_err(|e| e.to_string())?;
        // Paused until a start: some backends begin playing as the stream is built.
        let _ = stream.pause();
        Ok(stream)
    };
    match open() {
        Ok(stream) => {
            let _ = ready.send(Ok(()));
            // Until the player is dropped. A backend that can't pause plays silence.
            while let Ok(Command::Run(on)) = commands.recv() {
                let _ = if on { stream.play() } else { stream.pause() };
            }
            drop(stream);
        }
        Err(e) => {
            let _ = ready.send(Err(e));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stopped, the device may be let go after [`RELEASE`]; not while it plays, and not
    /// with a failure to show.
    #[test]
    fn the_device_is_let_go_a_while_after_a_stop() {
        let mut s = Sound::without_device(48_000);
        let now = Instant::now();
        assert_eq!(s.release_in(now), None, "never played");
        s.stop();
        let later = now + Duration::from_secs(1);
        assert!(s.release_in(later).is_some_and(|d| d > Duration::ZERO && d <= RELEASE));
        s.stop();
        assert!(s.release_in(later).is_some_and(|d| d > Duration::ZERO), "from the first stop, not each frame's");
        assert_eq!(s.release_in(now + RELEASE + Duration::from_secs(1)), Some(Duration::ZERO));
        s.error = Some("no device".into());
        assert_eq!(s.release_in(now + RELEASE * 2), None, "kept for its message");
    }

    /// A failed device's error outlives the pause after it, and is tried again only then.
    #[test]
    fn a_failure_is_kept_until_the_next_start() {
        let mut s = Sound::without_device(48_000);
        s.stop();
        assert!(!s.retry, "nothing failed");
        s.error = Some("no device".into());
        assert!(!s.retry, "not while playback goes on");
        s.stop();
        assert!(s.retry && s.error.is_some());
    }

    #[test]
    fn tempo_filters_for_each_speed() {
        assert_eq!(tempo_filter(1.0), "atempo=1.000000");
        assert_eq!(tempo_filter(2.0), "atempo=2.000000");
        assert_eq!(tempo_filter(0.25), "atempo=0.5,atempo=0.500000");
    }

    /// The sound decoded from a point, drained as a device would: its clock follows what
    /// was played, at the speed asked, and it ends with the sound.
    #[test]
    fn the_sound_is_decoded_and_its_clock_follows_what_is_played() {
        let d = std::env::temp_dir().join(format!("strake-video-sound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let video = d.join("tone.mp4");
        let made = tool("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=160x90:rate=10:duration=3")
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3:sample_rate=48000"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
            .arg(&video)
            .stdin(Stdio::null())
            .status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("ffmpeg not found: video sound not tested");
            return;
        }
        let rate = 8000;
        let mut s = Sound::without_device(rate);
        assert_eq!(s.follow(&video, 1.0, 2.0), Some(1.0), "started, holding playback there");
        assert_eq!(s.follow(&video, 1.0, 2.0), Some(1.0), "held until it is heard");
        // Drain half a second of the device's time: a second of video at 2×.
        let mut out = vec![0f32; 2 * rate as usize / 2];
        for _ in 0..200 {
            if s.shared.buf.lock().unwrap().len() >= out.len() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let waiting = s.shared.buf.lock().unwrap().len();
        s.shared.drain(&mut out, 2);
        let peak = out.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.05, "a tone was played: peak {peak}, {waiting} samples waiting");
        let p = s.follow(&video, 2.0, 2.0).expect("in step");
        assert!((p - 2.0).abs() < 1e-6, "{p}");
        // The cursor moved by hand: started again from there.
        assert_eq!(s.follow(&video, 0.2, 2.0), Some(0.2));
        assert_eq!(s.start.as_ref().map(|x| x.from), Some(0.2));
        // Moved by hand again before that start was heard: from there.
        assert_eq!(s.follow(&video, 0.6, 2.0), Some(0.6));
        assert_eq!(s.start.as_ref().map(|x| x.from), Some(0.6));
        // Played to the end: no clock, and not started again while the cursor goes on.
        let mut rest = vec![0f32; 2 * rate as usize];
        for _ in 0..300 {
            s.shared.drain(&mut rest, 2);
            if s.position().is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(s.position().is_none(), "ended");
        let end = s.ended_at.unwrap();
        assert!((end - 3.0).abs() < 0.1, "ended at {end}");
        assert_eq!(s.follow(&video, end + 0.2, 2.0), None);
        assert!(s.ended_at.is_some(), "not started again past the end");
        // A start never heard (the device not draining): playback held for a while, then
        // let go on silent, and not started again over and over.
        s.stop();
        assert_eq!(s.follow(&video, 1.0, 1.0), Some(1.0));
        s.start.as_mut().unwrap().at -= Duration::from_secs_f64(STARTING + 0.5);
        let g = s.shared.generation.load(Ordering::SeqCst);
        assert_eq!(s.follow(&video, 1.0, 1.0), None, "let go");
        assert!(s.shared.generation.load(Ordering::SeqCst) > g, "its decoder stopped");
        assert!(s.shared.buf.lock().unwrap().is_empty(), "nothing of it left to play");
        let at = s.start.as_ref().unwrap().at;
        assert_eq!(s.follow(&video, 1.8, 1.0), None);
        assert_eq!(s.start.as_ref().unwrap().at, at, "not started again");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
