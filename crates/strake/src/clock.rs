//! How times on the plots' timeline are shown: as time since boot or since the log's first
//! row, or as wall-clock time in UTC or the computer's time zone (for lining a log up with video or a ground station's
//! records). Wall-clock time comes from the log's GPS time (`Log::utc_offset`).

use egui_plot::{GridInput, GridMark};
use jiff::tz::TimeZone;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, serde::Serialize, serde::Deserialize)]
pub enum ClockMode {
    /// Time since the autopilot booted, as logged.
    #[default]
    Boot,
    Utc,
    /// The computer's time zone, with its daylight saving time at each moment shown.
    Local,
    /// Time since the log's first row: a log that starts long after boot reads from zero.
    LogStart,
}

impl ClockMode {
    pub const ALL: [ClockMode; 4] = [ClockMode::Boot, ClockMode::LogStart, ClockMode::Utc, ClockMode::Local];

    pub fn label(self) -> &'static str {
        match self {
            ClockMode::Boot => "Boot",
            ClockMode::Utc => "UTC",
            ClockMode::Local => "Local",
            ClockMode::LogStart => "Log start",
        }
    }
}

/// The computer's time zone, read once (UTC if it can't be told).
fn system_tz() -> TimeZone {
    static TZ: std::sync::OnceLock<TimeZone> = std::sync::OnceLock::new();
    TZ.get_or_init(|| TimeZone::try_system().unwrap_or(TimeZone::UTC)).clone()
}

/// Formats timeline times for one log: seconds since boot or since the log's start, or
/// wall-clock time when the log has GPS time and a wall clock was chosen.
#[derive(Clone)]
pub struct Clock {
    /// UTC Unix seconds = timeline time + `shift`; None for elapsed time.
    shift: Option<f64>,
    tz: TimeZone,
    /// Elapsed time = timeline time - `origin` (0 for boot time).
    origin: f64,
    /// Elapsed time counts from the log's start, not boot.
    log_start: bool,
}

/// Wall-clock grid steps, in seconds: decimal below a second, then the steps a clock face
/// suggests.
const STEPS: [f64; 27] = [
    0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0,
    900.0, 1800.0, 3600.0, 7200.0, 10800.0, 21600.0, 43200.0, 86400.0,
];

impl Clock {
    pub fn boot() -> Clock {
        Clock { shift: None, tz: TimeZone::UTC, origin: 0.0, log_start: false }
    }

    /// `utc_offset`: the log's UTC at log time 0; `log_start`: the log time of its first row;
    /// `plot_offset`: its offset on the timeline.
    pub fn new(mode: ClockMode, utc_offset: Option<f64>, log_start: f64, plot_offset: f64) -> Clock {
        let wall = matches!(mode, ClockMode::Utc | ClockMode::Local);
        let shift = utc_offset.filter(|u| u.is_finite() && wall).map(|u| u - plot_offset);
        let tz = if mode == ClockMode::Local { system_tz() } else { TimeZone::UTC };
        let from_start = mode == ClockMode::LogStart && log_start.is_finite();
        let origin = if from_start { log_start + plot_offset } else { 0.0 };
        Clock { shift, tz, origin, log_start: from_start }
    }

    #[cfg(test)]
    fn with_tz(utc_offset: f64, tz: TimeZone) -> Clock {
        Clock { shift: Some(utc_offset), tz, origin: 0.0, log_start: false }
    }

    /// Seconds since boot, or since the log's start, at timeline time `t`.
    pub fn elapsed(&self, t: f64) -> f64 {
        t - self.origin
    }

    /// Whether times show as a wall clock.
    pub fn is_wall(&self) -> bool {
        self.shift.is_some()
    }

    fn timestamp(unix: f64) -> Option<jiff::Timestamp> {
        let mut s = unix.floor();
        // Just below a whole second the fraction can round to 1 (1e9 ns), which jiff rejects.
        let mut ns = ((unix - s) * 1e9).round() as i64;
        if ns >= 1_000_000_000 {
            s += 1.0;
            ns -= 1_000_000_000;
        }
        jiff::Timestamp::new(s as i64, ns as i32).ok()
    }

    /// The time zone's offset from UTC at Unix time `unix`, in seconds.
    fn zone_offset(&self, unix: f64) -> f64 {
        Self::timestamp(unix).map_or(0.0, |ts| self.tz.to_offset(ts).seconds() as f64)
    }

    /// Wall-clock seconds since 1970 in the time zone (UTC plus the zone's offset then).
    fn wall(&self, t: f64) -> Option<f64> {
        let unix = t + self.shift?;
        unix.is_finite().then(|| unix + self.zone_offset(unix))
    }

    /// The zone's name at timeline time `t`, e.g. `UTC` or `CDT`.
    pub fn zone(&self, t: f64) -> String {
        match self.shift.and_then(|s| Self::timestamp(t + s)) {
            Some(ts) => self.tz.to_offset_info(ts).abbreviation().to_string(),
            None => String::new(),
        }
    }

    /// A readout: `05:00.000` elapsed, or `14:32:10.250` on the wall clock.
    pub fn fmt(&self, t: f64) -> String {
        match self.wall(t) {
            Some(w) => hms(w, 3),
            None => crate::util::fmt_time(self.elapsed(t)),
        }
    }

    /// Date and time with the zone, for a tooltip: `2026-12-19 14:32:10.250 CST`.
    pub fn fmt_full(&self, t: f64) -> String {
        match self.wall(t) {
            Some(w) => {
                // Rounded as shown, so the date turns over with the time at midnight.
                let w = (w * 1000.0).round() / 1000.0;
                let (y, m, d) = crate::util::civil_from_days(w.div_euclid(86_400.0) as i64);
                format!("{y:04}-{m:02}-{d:02} {} {}", hms(w, 3), self.zone(t))
            }
            None if self.log_start => format!("{:.3} s since log start", self.elapsed(t)),
            None => format!("{t:.3} s since boot"),
        }
    }

    /// A time-axis label for a grid mark `step` seconds from its neighbors.
    pub fn axis_label(&self, t: f64, step: f64) -> String {
        match self.wall(t) {
            Some(w) => {
                let decimals = [1.0, 0.1, 0.01].iter().position(|&s| step >= s * 0.999).unwrap_or(3);
                hms(w, decimals)
            }
            None => format!("{:.1}", self.elapsed(t)),
        }
    }

    /// Time-axis grid marks on round wall-clock times (every 10 s, 1 min, 5 min, …), or
    /// egui_plot's own on round elapsed times.
    pub fn grid(&self, g: GridInput) -> Vec<GridMark> {
        let (lo, hi) = g.bounds;
        // One zone offset for the whole view (taken at its middle): a daylight saving change
        // inside the view moves the marks after it, not the labels.
        let Some(c) = self.shift.map(|s| s + self.zone_offset((lo + hi) / 2.0 + s)) else {
            let o = self.origin;
            let marks = egui_plot::log_grid_spacer(10)(GridInput { bounds: (lo - o, hi - o), ..g });
            return marks.into_iter().map(|m| GridMark { value: m.value + o, ..m }).collect();
        };
        if !(lo.is_finite() && hi.is_finite() && hi > lo) {
            return Vec::new();
        }
        let level = |from: usize, at_least: f64| STEPS[from..].iter().position(|&s| s >= at_least).map(|i| i + from);
        let i0 = level(0, g.base_step_size).unwrap_or(STEPS.len() - 1);
        let i1 = level(i0, STEPS[i0] * 4.0).unwrap_or(STEPS.len() - 1);
        let i2 = level(i1, STEPS[i1] * 4.0).unwrap_or(STEPS.len() - 1);
        // Keyed by whole milliseconds of wall time, each with the coarsest step it is on.
        let mut marks: std::collections::BTreeMap<i64, f64> = Default::default();
        for step in [STEPS[i0], STEPS[i1], STEPS[i2]] {
            let (k0, k1) = (((lo + c) / step).ceil(), ((hi + c) / step).floor());
            if k1 - k0 > 5000.0 {
                continue;
            }
            let mut k = k0;
            while k <= k1 {
                let e = marks.entry((k * step * 1000.0).round() as i64).or_insert(step);
                *e = e.max(step);
                k += 1.0;
            }
        }
        marks.into_iter().map(|(ms, step_size)| GridMark { value: ms as f64 / 1000.0 - c, step_size }).collect()
    }
}

/// `HH:MM:SS` of the day, with `decimals` (0–3) of a second.
fn hms(w: f64, decimals: usize) -> String {
    let scale = 10i64.pow(decimals as u32);
    let units = (w * scale as f64).round() as i64;
    let secs = units.div_euclid(scale).rem_euclid(86_400);
    let base = format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60);
    if decimals == 0 {
        base
    } else {
        format!("{base}.{:0w$}", units.rem_euclid(scale), w = decimals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2025-12-19 14:32:00 UTC at log time 0.
    const T0: f64 = 1_766_154_720.0;

    #[test]
    fn boot_time_is_as_before() {
        let c = Clock::new(ClockMode::Boot, Some(T0), 40.0, 0.0);
        assert!(!c.is_wall());
        assert_eq!(c.fmt(300.0), "05:00.000");
        assert_eq!(c.axis_label(12.34, 1.0), "12.3");
        // Without GPS time, a wall clock falls back to boot time.
        assert!(!Clock::new(ClockMode::Utc, None, 0.0, 0.0).is_wall());
    }

    #[test]
    fn log_start_counts_from_the_first_row() {
        // The log starts 40 s after boot and sits 5 s along the timeline.
        let c = Clock::new(ClockMode::LogStart, Some(T0), 40.0, 5.0);
        assert!(!c.is_wall());
        assert_eq!(c.elapsed(45.0), 0.0);
        assert_eq!(c.fmt(105.0), "01:00.000");
        assert_eq!(c.fmt_full(57.5), "12.500 s since log start");
        assert_eq!(c.axis_label(57.34, 1.0), "12.3");
        // Grid marks fall on round elapsed times, not round boot times.
        let g = c.grid(GridInput { bounds: (45.0, 145.0), base_step_size: 8.0 });
        assert!(!g.is_empty());
        for m in &g {
            let e = c.elapsed(m.value);
            assert!((e / 10.0 - (e / 10.0).round()).abs() < 1e-9, "{e} not on a 10 s step");
        }
    }

    #[test]
    fn utc_readouts() {
        let c = Clock::new(ClockMode::Utc, Some(T0), 0.0, 0.0);
        assert_eq!(c.fmt(10.25), "14:32:10.250");
        assert_eq!(c.fmt(-0.0004), "14:32:00.000");
        assert_eq!(c.fmt_full(59.9996), "2025-12-19 14:33:00.000 UTC");
        assert_eq!(c.axis_label(10.0, 10.0), "14:32:10");
        assert_eq!(c.axis_label(10.5, 0.5), "14:32:10.5");
        assert_eq!(c.axis_label(10.25, 0.05), "14:32:10.25");
        // A timeline offset moves the log, not the clock.
        let shifted = Clock::new(ClockMode::Utc, Some(T0), 0.0, 5.0);
        assert_eq!(shifted.fmt(15.25), "14:32:10.250");
    }

    /// Rounding to the shown millisecond carries into the date at midnight, and a time just
    /// below a whole second still converts (its fraction rounds to a whole 1e9 ns).
    #[test]
    fn midnight_and_whole_seconds_round_over() {
        let c = Clock::new(ClockMode::Utc, Some(T0), 0.0, 0.0);
        // T0 is 14:32 UTC: midnight is 9 h 28 min later.
        assert_eq!(c.fmt_full(34_080.0 - 0.0004), "2025-12-20 00:00:00.000 UTC");
        let ts = Clock::timestamp(-1e-17).expect("converts");
        assert_eq!((ts.as_second(), ts.subsec_nanosecond()), (0, 0));
    }

    #[test]
    fn local_time_follows_daylight_saving() {
        let tz = TimeZone::get("America/Chicago").unwrap();
        // 2025-03-09 07:59:00 UTC is 01:59 CST; two minutes later it is 03:01 CDT.
        let c = Clock::with_tz(1_741_507_140.0, tz);
        assert_eq!(c.fmt(0.0), "01:59:00.000");
        assert_eq!(c.zone(0.0), "CST");
        assert_eq!(c.fmt(120.0), "03:01:00.000");
        assert_eq!(c.zone(120.0), "CDT");
    }

    #[test]
    fn grid_marks_fall_on_round_clock_times() {
        let c = Clock::with_tz(T0 + 7.3, TimeZone::UTC);
        let g = c.grid(GridInput { bounds: (0.0, 600.0), base_step_size: 8.0 });
        assert!(!g.is_empty());
        for m in &g {
            let w = m.value + T0 + 7.3;
            assert!((w / 10.0 - (w / 10.0).round()).abs() < 1e-6, "{w} not on a 10 s step");
        }
        // Whole minutes are on the coarser lines.
        let minute = g.iter().find(|m| ((m.value + T0 + 7.3).round() as i64) % 60 == 0).unwrap();
        assert!(minute.step_size >= 60.0);
        assert!(c.grid(GridInput { bounds: (f64::NAN, 1.0), base_step_size: 1.0 }).is_empty());
    }
}
