//! Open-time measurement, for development: with `STRAKE_TIMING` set, each log opened
//! prints, to standard error, how long each stage took from the moment it was asked for:
//!
//! - `read`: the file parsed (on the loading thread)
//! - `ready`: the log set up in the app (tracks, map) and shown
//! - `frame`: the first frame built with it
//! - `plot`: the first frame in which the plots drawn hold series and none of them is still
//!   being read (one that fails to evaluate counts as done)
//!
//! `STRAKE_TIMING=exit` also closes the window after `plot`, or after the second frame with
//! the log if no plot drawn holds a series, for scripted runs:
//! `STRAKE_TIMING=exit STRAKE_SERIES=ATT.Roll strake log.bin`.

use std::sync::Mutex;
use std::time::Instant;

/// The open being timed: when it was asked for, and the stages printed so far.
struct Open {
    name: String,
    start: Instant,
    printed: Vec<&'static str>,
    /// This frame: a plot holding series was drawn, and one of them was still being read.
    drawn: bool,
    reading: bool,
    /// Frames built since the log was ready.
    frames: u32,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);

fn mode() -> Option<&'static str> {
    static MODE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    MODE.get_or_init(|| std::env::var("STRAKE_TIMING").ok().filter(|v| !v.is_empty())).as_deref()
}

/// Whether timing is on.
pub fn on() -> bool {
    mode().is_some()
}

/// A log was asked for: time it (the latest one asked for, if several).
pub fn start(path: &std::path::Path) {
    if !on() {
        return;
    }
    let name = path.file_name().map_or(path.display().to_string(), |n| n.to_string_lossy().into());
    *lock() = Some(Open { name, start: Instant::now(), printed: Vec::new(), drawn: false, reading: false, frames: 0 });
}

/// `stage` reached, if not before.
pub fn mark(stage: &'static str) {
    if !on() {
        return;
    }
    if let Some(o) = lock().as_mut() {
        if !o.printed.contains(&stage) {
            eprintln!("strake timing: {} {stage} {:.0} ms", o.name, o.start.elapsed().as_secs_f64() * 1e3);
            o.printed.push(stage);
        }
    }
}

/// A plot holding series was drawn this frame; `reading`: some of them are still being read.
/// Only plots drawn report, so one in a tab not shown doesn't hold the run up.
pub fn plot_drawn(reading: bool) {
    if let Some(o) = lock().as_mut() {
        o.drawn = true;
        o.reading |= reading;
    }
}

/// A frame was built: marks `frame` once the log is in, then `plot`; true when a run with
/// `STRAKE_TIMING=exit` is done.
pub fn frame_end() -> bool {
    if !on() {
        return false;
    }
    let (ready, drawn, reading, frames) = match lock().as_mut() {
        Some(o) => {
            let ready = o.printed.contains(&"ready");
            let seen = (ready, o.drawn, o.reading, o.frames);
            (o.drawn, o.reading) = (false, false);
            o.frames += u32::from(ready);
            seen
        }
        None => return false,
    };
    if !ready {
        return false;
    }
    mark("frame");
    let plotted = drawn && !reading;
    if plotted {
        mark("plot");
    }
    // Nothing to plot: a frame more, in case series are added once the log is in.
    mode() == Some("exit") && (plotted || (!drawn && frames >= 1))
}

fn lock() -> std::sync::MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}
