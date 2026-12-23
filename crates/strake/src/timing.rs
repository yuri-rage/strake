//! Open-time measurement, for development: with `STRAKE_TIMING` set, each log opened
//! prints, to standard error, how long each stage took from the moment it was asked for:
//!
//! - `read`: the file parsed (on the loading thread)
//! - `ready`: the log set up in the app (tracks, map) and shown
//! - `frame`: the first frame built with it
//! - `plot`: the first frame whose plots show every series they hold (not still being
//!   read), if they hold any
//!
//! `STRAKE_TIMING=exit` also closes the window after `plot` (or `frame`, if no plot holds a
//! series), for scripted runs: `STRAKE_TIMING=exit STRAKE_SERIES=ATT.Roll strake log.bin`.

use std::sync::Mutex;
use std::time::Instant;

/// The open being timed: when it was asked for, and the stages printed so far.
struct Open {
    name: String,
    start: Instant,
    printed: Vec<&'static str>,
    /// The plots showed all their series this frame.
    plotted: bool,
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
    *lock() = Some(Open { name, start: Instant::now(), printed: Vec::new(), plotted: false });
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

/// The plots show every series they hold this frame.
pub fn plotted() {
    if let Some(o) = lock().as_mut() {
        o.plotted |= o.printed.contains(&"ready");
    }
}

/// A frame was built: marks `frame` once the log is in, then `plot`; true when a run with
/// `STRAKE_TIMING=exit` is done. `any_series`: whether any plot holds a series.
pub fn frame_end(any_series: bool) -> bool {
    if !on() {
        return false;
    }
    let (ready, plotted) = match lock().as_ref() {
        Some(o) => (o.printed.contains(&"ready"), o.plotted),
        None => return false,
    };
    if !ready {
        return false;
    }
    mark("frame");
    if plotted {
        mark("plot");
    }
    mode() == Some("exit") && (plotted || !any_series)
}

fn lock() -> std::sync::MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}
