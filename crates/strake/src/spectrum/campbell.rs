//! The Campbell view of the Spectrum pane: the average spectrum at each motor speed, with
//! the notch centers over it. Noise from the motors climbs with their speed, along lines
//! through the origin; a resonance stays at one frequency.
//!
//! As WebTools' Filter Review (PR #410), except that the notch lines are the centers the
//! simulated filters use, at the same times as the spectra, and every motor's speed is read
//! at those times before averaging.

use super::*;
use crate::filter_sim::HarmonicNotch;
use logcore::Log;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, TryRecvError};

/// A speed older than this is not known (`ESC_RPM_DATA_TIMEOUT_US` in AP_ESC_Telem.h).
const MAX_GAP: f64 = 1.0;
/// A sample this many times higher than both of its neighbors is a telemetry glitch.
const GLITCH: f64 = 4.0;
/// The most speed steps drawn: a wider range gets wider steps.
const MAX_COLUMNS: i64 = 1024;

/// What the spectra are sorted by.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Speed {
    /// The mean of the ESCs (those of the notch that follows them, when it names some).
    EscAverage,
    /// One table's field: `ESC[8].RPM`, `RPM[0].RPM`, `RPM.rpm1`.
    Field(String, String),
    Throttle,
}

impl Speed {
    fn label(&self) -> String {
        match self {
            Speed::EscAverage => "ESC average".into(),
            Speed::Field(t, f) => format!("{t}.{f}"),
            Speed::Throttle => "Throttle".into(),
        }
    }

    fn unit(&self) -> &'static str {
        if *self == Speed::Throttle {
            "%"
        } else {
            "RPM"
        }
    }
}

/// The ESC messages, by number.
fn esc_tables(log: &Log) -> Vec<&logcore::MsgTable> {
    let mut v: Vec<_> = log.messages.values().filter(|t| t.base == "ESC" && t.has_num("RPM")).collect();
    v.sort_by_key(|t| t.instance.unwrap_or(0));
    v
}

/// The speeds a log can have, measured ones first. Reads no values.
fn speeds(log: &Log) -> Vec<Speed> {
    let field = |t: &logcore::MsgTable, f: &str| Speed::Field(t.name.clone(), f.into());
    let escs = esc_tables(log);
    let mut out = Vec::new();
    if escs.len() > 1 {
        out.push(Speed::EscAverage);
    }
    out.extend(escs.iter().map(|t| field(t, "RPM")));
    let mut rpm: Vec<_> = log.messages.values().filter(|t| t.base == "RPM").collect();
    rpm.sort_by_key(|t| t.instance.unwrap_or(0));
    for t in rpm {
        out.extend(["RPM", "rpm1", "rpm2"].iter().filter(|f| t.has_num(f)).map(|f| field(t, f)));
    }
    let has = |m: &str, f: &str| log.messages.get(m).is_some_and(|t| t.has_num(f));
    if has("RATE", "AOut") || has("CTUN", "ThO") {
        out.push(Speed::Throttle);
    }
    out
}

/// One logged speed, ready to be read at any time.
#[derive(Clone, Debug, Default)]
struct Samples {
    t: Vec<f64>,
    v: Vec<f64>,
}

impl Samples {
    /// From logged values, those not known (NaN) left out. A reversed motor's sign is only
    /// its direction. With `glitches`, single samples far above both neighbors go too.
    fn new(time: &[f64], values: impl Iterator<Item = f64>, glitches: bool) -> Self {
        let mut all: Vec<(f64, f64)> = Vec::new();
        for (&t, v) in time.iter().zip(values) {
            if t.is_finite() && v.is_finite() && all.last().is_none_or(|l| t > l.0) {
                all.push((t, v.abs()));
            }
        }
        let keep = |i: usize| {
            let (Some(a), Some(b)) = (i.checked_sub(1).and_then(|i| all.get(i)), all.get(i + 1)) else { return true };
            let (t, v) = all[i];
            !glitches || t - a.0 > MAX_GAP || b.0 - t > MAX_GAP || v <= GLITCH * a.1.max(b.1)
        };
        let (t, v) = (0..all.len()).filter(|&i| keep(i)).map(|i| all[i]).unzip();
        Samples { t, v }
    }

    /// The value at `t`, between samples no more than [`MAX_GAP`] apart.
    fn at(&self, t: f64) -> Option<f64> {
        let i = self.t.partition_point(|&x| x < t);
        if self.t.get(i) == Some(&t) {
            return Some(self.v[i]);
        }
        let a = i.checked_sub(1)?;
        let (t0, t1) = (self.t[a], *self.t.get(i)?);
        (t1 - t0 <= MAX_GAP).then(|| self.v[a] + (t - t0) / (t1 - t0) * (self.v[i] - self.v[a]))
    }
}

/// The mean of one or more logged speeds.
#[derive(Clone, Debug, Default)]
struct SpeedTrack(Vec<Samples>);

impl SpeedTrack {
    /// Reads the fields: for a worker thread. `esc_mask`: the ESCs averaged (0 for all).
    fn load(log: &Log, speed: &Speed, esc_mask: u32) -> Self {
        let read = |t: &logcore::MsgTable, f: &str, k: f64, glitches: bool| {
            let v = t.num(f)?;
            Some(Samples::new(&t.time, v.iter().map(|v| v * k), glitches))
        };
        let used = |t: &&logcore::MsgTable| {
            let i = t.instance.unwrap_or(0).max(0) as u32;
            esc_mask == 0 || (i < 32 && esc_mask & (1 << i) != 0)
        };
        let table = |name: &str| log.messages.get(name);
        SpeedTrack(match speed {
            Speed::EscAverage => {
                esc_tables(log).into_iter().filter(used).filter_map(|t| read(t, "RPM", 1.0, true)).collect()
            }
            Speed::Field(name, f) => table(name)
                .and_then(|t| {
                    if t.base != "RPM" {
                        return read(t, f, 1.0, true);
                    }
                    // A sensor's bad readings: by its health, or logged negative before that.
                    let (v, health) = (t.num(f)?, t.num("H"));
                    let ok = |i: usize, v: f64| match &health {
                        Some(h) => h.get(i).is_some_and(|h| *h != 0.0),
                        None => v >= 0.0,
                    };
                    let v = v.iter().enumerate().map(|(i, &v)| if ok(i, v) { v } else { f64::NAN });
                    Some(Samples::new(&t.time, v, true))
                })
                .into_iter()
                .collect(),
            // RATE.AOut, or CTUN.ThO where that is 0 throughout, as the notch tracking reads it.
            Speed::Throttle => {
                let percent = |m: &str, f: &str| {
                    let mut s = read(table(m)?, f, 100.0, false)?;
                    let max = s.v.iter().copied().fold(0.0, f64::max);
                    // (Plane logs ThO in percent)
                    if max > 150.0 {
                        s.v.iter_mut().for_each(|v| *v /= 100.0);
                    }
                    (max > 0.0).then_some(s)
                };
                percent("RATE", "AOut").or_else(|| percent("CTUN", "ThO")).into_iter().collect()
            }
        })
    }

    fn at(&self, t: f64) -> Option<f64> {
        let (sum, n) = self.0.iter().filter_map(|s| s.at(t)).fold((0.0, 0), |a, v| (a.0 + v, a.1 + 1));
        (n > 0).then_some(sum / n as f64)
    }

    fn turns(&self) -> bool {
        self.0.iter().any(|s| s.v.iter().any(|v| *v > 0.0))
    }
}

/// A notch whose center is drawn.
struct Notch {
    filter: HarmonicNotch,
    freq_hz: f64,
    track: Option<Tracking>,
}

/// The simulated filters, to estimate the spectra after them.
struct Filters {
    filter: FilterConfig,
    bank: FilterBank,
    tl: Arc<Timelines>,
    fs: f64,
    /// The axis's error notch, and the rate it runs at.
    nef: Option<ControllerNotch>,
    rate_hz: f64,
}

struct Job {
    results: Arc<Vec<Result<Spectrum, String>>>,
    /// The series drawn, and the one that sets the colors (logged before the filters).
    series: usize,
    reference: Option<usize>,
    log: Arc<Log>,
    /// The log's offset on the timeline.
    off: f64,
    /// The speed asked for, else the first of the log's that isn't 0 throughout.
    speed: Option<Speed>,
    esc_mask: u32,
    /// By notch number (from 0).
    notches: Vec<Option<Notch>>,
    filters: Option<Filters>,
    display: SpecDisplay,
}

/// A notch's center against speed, at one harmonic of one source.
struct NotchLine {
    notch: usize,
    harmonic: u32,
    /// Speed and Hz, NaN where the notch is off or the speed was not flown.
    pts: Vec<[f64; 2]>,
}

/// The view, ready to draw. The grids' "time" is speed.
struct Campbell {
    speed: Speed,
    track: SpeedTrack,
    off: f64,
    display: SpecDisplay,
    grid: SpecGrid,
    /// Sets the color range, when that isn't `grid`'s own.
    colors: Option<SpecGrid>,
    lines: Vec<NotchLine>,
    /// FFT segments with no speed, with the motors stopped, and in all.
    missing: usize,
    stopped: usize,
    total: usize,
}

/// The segments of `sp` by speed step, and how many had no speed or stood still.
struct Steps {
    width: f64,
    by_step: BTreeMap<i64, Vec<usize>>,
    missing: usize,
    stopped: usize,
}

impl Steps {
    fn new(sp: &Spectrum, speed: &Speed, at: impl Fn(f64) -> Option<f64>) -> Self {
        // One frequency bin of rotor frequency, or 1% of throttle.
        let mut width = if *speed == Speed::Throttle { 1.0 } else { 60.0 * sp.rate / sp.seg as f64 };
        let speeds: Vec<Option<f64>> = sp.segs.iter().map(|s| at(s.t)).collect();
        let top = speeds.iter().flatten().copied().fold(0.0, f64::max);
        width *= (top / width / MAX_COLUMNS as f64).ceil().max(1.0);
        let mut out = Steps { width, by_step: BTreeMap::new(), missing: 0, stopped: 0 };
        for (i, v) in speeds.iter().enumerate() {
            match v.map(|v| (v / width).round() as i64) {
                None => out.missing += 1,
                Some(0) => out.stopped += 1,
                Some(step) => out.by_step.entry(step).or_default().push(i),
            }
        }
        out
    }

    /// `value(segment, bin)` summed over each step's segments, as grid columns by `column`,
    /// from the first step flown to the last. None when no segment has a speed.
    fn grid(
        &self,
        sp: &Spectrum,
        add: impl Fn(&Segment, &mut [f64]) + Sync,
        column: impl Fn(&[f64], usize, usize) -> Vec<f32>,
    ) -> Option<SpecGrid> {
        let (first, last) = (*self.by_step.first_key_value()?.0, *self.by_step.last_key_value()?.0);
        let bins = sp.freq.len();
        let height = bins.min(256);
        let width = (last - first + 1) as usize;
        let mut vals = vec![f32::NAN; width * height];
        for (step, segs) in &self.by_step {
            let sum = segs
                .par_iter()
                .with_min_len(16)
                .fold(
                    || vec![0.0f64; bins],
                    |mut acc, &i| {
                        add(&sp.segs[i], &mut acc);
                        acc
                    },
                )
                .reduce(
                    || vec![0.0f64; bins],
                    |mut a, b| {
                        a.iter_mut().zip(&b).for_each(|(a, b)| *a += b);
                        a
                    },
                );
            let x = (step - first) as usize;
            for (r, v) in column(&sum, segs.len(), height).into_iter().enumerate() {
                vals[r * width + x] = v;
            }
        }
        Some(SpecGrid {
            t0: (first as f64 - 0.5) * self.width,
            t1: (last as f64 + 0.5) * self.width,
            f_top: bins as f64 * sp.rate / sp.seg as f64,
            width,
            height,
            vals,
        })
    }
}

fn compute(job: &Job) -> Result<Campbell, String> {
    let sp = job.results.get(job.series).ok_or("No spectrum data for this series.")?.as_ref().map_err(Clone::clone)?;
    let choices = match &job.speed {
        Some(s) => vec![s.clone()],
        None => speeds(&job.log),
    };
    let (speed, track) = choices
        .into_iter()
        .map(|s| {
            let t = SpeedTrack::load(&job.log, &s, job.esc_mask);
            (s, t)
        })
        .find(|(_, t)| t.turns())
        .ok_or("This speed is 0 throughout the log: pick another.")?;
    let steps = Steps::new(sp, &speed, |t| track.at(t - job.off));
    let no_speed = || format!("{} is missing or 0 in this time range.", speed.label());
    let raw = |sp: &Spectrum, steps: &Steps| {
        steps.grid(
            sp,
            |s, acc| acc.iter_mut().zip(&s.power).for_each(|(a, p)| *a += *p as f64),
            |sum, n, height| amp_rows(sp, sum, n, height),
        )
    };
    let filters = job.filters.as_ref().filter(|_| job.display != SpecDisplay::Raw);
    let (grid, display) = match filters {
        None => (raw(sp, &steps).ok_or_else(no_speed)?, SpecDisplay::Raw),
        Some(f) => {
            let z: Vec<ZTerms> = sp.freq.iter().map(|&hz| ZTerms::new(hz, f.fs)).collect();
            let nef: Option<Vec<f32>> =
                f.nef.map(|n| sp.freq.iter().map(|&hz| n.mag_sq(hz, f.rate_hz) as f32).collect());
            let fixed = static_of(&f.filter, &f.bank);
            let gain = |t: f64| {
                let mut g = gyro_gain(&f.bank, &fixed, &f.tl, &z, &[t - job.off]);
                if let Some(nef) = &nef {
                    g.iter_mut().zip(nef).for_each(|(g, n)| *g *= n);
                }
                g
            };
            let constant = f.tl.iter().all(Option::is_none).then(|| gain(0.0));
            let attenuation = job.display == SpecDisplay::Attenuation;
            let add = |s: &Segment, acc: &mut [f64]| {
                let own;
                let g = match &constant {
                    Some(g) => g,
                    None => {
                        own = gain(s.t);
                        &own
                    }
                };
                for ((a, p), g) in acc.iter_mut().zip(&s.power).zip(g) {
                    *a += if attenuation { *g as f64 } else { *p as f64 * *g as f64 };
                }
            };
            let grid = steps.grid(sp, add, |sum, n, height| {
                if attenuation {
                    let mean: Vec<f32> = sum.iter().map(|g| (g / n as f64) as f32).collect();
                    gain_rows(&mean, height)
                } else {
                    amp_rows(sp, sum, n, height)
                }
            });
            let grid = grid.ok_or_else(no_speed)?;
            (grid, job.display)
        }
    };
    let colors = match display {
        SpecDisplay::Filtered => raw(sp, &steps),
        _ => job
            .reference
            .filter(|&r| r != job.series)
            .and_then(|r| job.results.get(r)?.as_ref().ok())
            .and_then(|sp| raw(sp, &Steps::new(sp, &speed, |t| track.at(t - job.off)))),
    };
    Ok(Campbell {
        lines: notch_lines(sp, &steps, &job.notches, job.off),
        track,
        off: job.off,
        display,
        grid,
        colors,
        missing: steps.missing,
        stopped: steps.stopped,
        total: sp.segs.len(),
        speed,
    })
}

/// Each notch's mean center over the segments of each step, per harmonic and source: the
/// centers the filters run at, held at their minimum and gone where the notch is off.
fn notch_lines(sp: &Spectrum, steps: &Steps, notches: &[Option<Notch>], off: f64) -> Vec<NotchLine> {
    let mut out = Vec::new();
    for (notch, n) in notches.iter().enumerate() {
        let Some(n) = n else { continue };
        let sources = n.track.as_ref().map_or(1, |t| t.sources.len());
        // By source and harmonic, then step: the sum of its centers and their number. (A
        // double or triple notch is spread evenly around its center.)
        let mut sums: BTreeMap<(usize, u32), BTreeMap<i64, (f64, u32)>> = BTreeMap::new();
        for (&step, segs) in &steps.by_step {
            for &i in segs {
                let centers = match &n.track {
                    Some(tr) => tr.centers_at(sp.segs[i].t - off),
                    None => vec![n.freq_hz],
                };
                for (k, &c) in centers.iter().enumerate().take(sources) {
                    for a in n.filter.active(&[c]) {
                        let s = sums.entry((k, a.harmonic)).or_default().entry(step).or_default();
                        *s = (s.0 + a.center_hz, s.1 + 1);
                    }
                }
            }
        }
        for ((_, harmonic), by_step) in sums {
            let mut pts = Vec::new();
            let mut last = None;
            for (step, (sum, n)) in by_step {
                if last.is_some_and(|l| step > l + 1 && steps.by_step.range(l + 1..step).next().is_some()) {
                    pts.push([f64::NAN; 2]);
                }
                pts.push([step as f64 * steps.width, sum / n as f64]);
                last = Some(step);
            }
            out.push(NotchLine { notch, harmonic, pts });
        }
    }
    out
}

/// The Campbell view's state.
#[derive(Default)]
pub(super) struct State {
    /// The speed picked, by log: another log goes back to its own first.
    speed: Option<(LogId, Speed)>,
    shown: Option<(u64, Result<Campbell, String>)>,
    job: Option<(u64, Receiver<Result<Campbell, String>>)>,
    /// The picture, by the result's key and dB.
    tex: Option<((u64, bool), egui::TextureHandle)>,
}

/// What the pane has worked out for the view.
pub(super) struct View<'a> {
    pub sources: &'a [Source],
    pub cx: Option<&'a SimContext>,
    /// The log `cx` is of.
    pub cx_log: Option<LogId>,
    /// Hz or RPM on the frequency axis, and its scale.
    pub unit: &'static str,
    pub per_hz: f64,
    pub fit: bool,
}

pub(super) fn show(ui: &mut egui::Ui, st: &mut AppState, view: &View) {
    let sources = view.sources;
    let mut idx = st.spectrum.spec_series.min(sources.len().saturating_sub(1));
    let Some(source) = sources.get(idx) else { return };
    let Some((log, off, log_key)) = st.log(source.log).map(|l| (l.log.clone(), l.offset(), l.key())) else { return };
    let choices = speeds(&log);
    if choices.is_empty() {
        ui.label(
            RichText::new("No motor speed in this log: this view needs ESC.RPM, RPM, RATE.AOut or CTUN.ThO.").weak(),
        );
        return;
    }
    let source_log = source.log;
    // Without Filter sim, the notches are the log's own.
    let sim = st.spectrum.opts.sim;
    let picked = st.spectrum.campbell.speed.as_ref().filter(|(l, s)| *l == source_log && choices.contains(s));
    let mut speed = picked.map(|(_, s)| s.clone());
    let used = match &st.spectrum.campbell.shown {
        Some((_, Ok(c))) if speed.is_none() && choices.contains(&c.speed) => c.speed.clone(),
        _ => speed.clone().unwrap_or_else(|| choices[0].clone()),
    };
    ui.horizontal_wrapped(|ui| {
        if sources.len() > 1 {
            egui::ComboBox::from_id_salt("campbell-series").selected_text(sources[idx].name.as_str()).show_ui(
                ui,
                |ui| {
                    for (k, s) in sources.iter().enumerate() {
                        ui.selectable_value(&mut idx, k, &s.name);
                    }
                },
            );
        }
        ui.label("against");
        egui::ComboBox::from_id_salt("campbell-speed")
            .selected_text(used.label())
            .show_ui(ui, |ui| {
                for s in &choices {
                    if ui.selectable_label(*s == used, s.label()).clicked() {
                        speed = Some(s.clone());
                    }
                }
            })
            .response
            .on_hover_text("The motor speed the spectra are sorted by, or the throttle where no speed was logged");
        if sim {
            display_picker(ui, &mut st.spectrum.opts.spec_display, "speed");
        }
        ui.checkbox(&mut st.spectrum.opts.campbell_notches, "Notches").on_hover_text(
            "Where each notch's center was at each speed, at each of its harmonics. Without Filter sim, by the \
             log's own parameters.",
        );
    });
    st.spectrum.spec_series = idx;
    st.spectrum.campbell.speed = speed.clone().map(|s| (source_log, s));
    if sources[idx].log != source_log {
        // Another log's series was picked: its speeds are listed next frame.
        ui.ctx().request_repaint();
        return;
    }

    let cx = view.cx.filter(|_| view.cx_log == Some(source_log));
    let post = cx.is_some_and(|cx| cx.post.get(idx).copied().unwrap_or(false));
    let axis = cx.and_then(|cx| cx.axes.get(idx).copied().flatten());
    let display = if sim && cx.is_some() && !post { st.spectrum.opts.spec_display } else { SpecDisplay::Raw };
    let setup = cx.map(|cx| match &cx.orig {
        Some(o) if !sim => (&o.filter, &o.bank, &o.tracks, o.key),
        _ => (&cx.filter, &cx.bank, &cx.tracks, cx.tracks_key),
    });
    let spec_gen = st.spectrum.spec_gen;
    let key = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (spec_gen, idx, &speed, log_key, off.to_bits(), display as u8, setup.as_ref().map(|s| s.3)).hash(&mut h);
        if let Some(cx) = cx.filter(|_| display != SpecDisplay::Raw) {
            sim_key(cx, spec_gen).hash(&mut h);
        }
        h.finish()
    };
    let ss = &mut st.spectrum;
    let state = &mut ss.campbell;
    if let Some((k, rx)) = &state.job {
        match rx.try_recv() {
            Ok(done) => {
                state.shown = Some((*k, done));
                state.job = None;
            }
            Err(TryRecvError::Disconnected) => state.job = None,
            Err(TryRecvError::Empty) => {}
        }
    }
    let current = state.shown.as_ref().is_some_and(|(k, _)| *k == key);
    // The estimate needs these filters' own timelines, which the simulation builds.
    let tl = cx.and_then(|cx| ss.timelines.iter().find(|e| e.0 == cx.tracks_key).map(|e| e.2.clone()));
    if !current && state.job.is_none() && (display == SpecDisplay::Raw || tl.is_some()) {
        let Some(shown) = &ss.shown else { return };
        let filters = cx.zip(tl).filter(|_| display != SpecDisplay::Raw).map(|(cx, tl)| Filters {
            filter: cx.filter.clone(),
            bank: cx.bank.clone(),
            tl,
            fs: cx.fs,
            nef: axis.and_then(|a| cx.nefs[a.index()]),
            rate_hz: cx.rate_hz,
        });
        let notches = setup.map_or(Vec::new(), |(filter, bank, tracks, _)| {
            let notch = |((cfg, hn), tr): ((&NotchConfig, &Option<HarmonicNotch>), &Track)| {
                Some(Notch { filter: hn.clone()?, freq_hz: cfg.freq_hz, track: tr.as_ref().ok().cloned().flatten() })
            };
            filter.notches.iter().zip(&bank.notches).zip(&tracks.notches).map(notch).collect()
        });
        let same_axis = |cx: &SimContext, k: usize| !cx.post[k] && cx.axes[k] == axis && sources[k].log == source_log;
        let job = Job {
            results: shown.results.clone(),
            series: idx,
            reference: cx.filter(|_| post).and_then(|cx| (0..sources.len()).find(|&k| same_axis(cx, k))),
            esc_mask: FilterConfig::from_log(&log)
                .notches
                .iter()
                .filter(|n| n.enabled && n.mode == NotchMode::Esc)
                .find_map(|n| n.esc_mask.filter(|&m| m != 0))
                .unwrap_or(0),
            log,
            off,
            speed,
            notches,
            filters,
            display,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::util::guarded("The Campbell view", || compute(&job)));
            ctx.request_repaint();
        });
        state.job = Some((key, rx));
    }
    let Some((shown_key, res)) = &state.shown else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Computing…");
        });
        return;
    };
    let c = match res {
        Ok(c) => c,
        Err(e) => {
            ui.label(RichText::new(e).weak());
            return;
        }
    };
    let mut left_out = Vec::new();
    if c.stopped > 0 {
        left_out.push(format!("{} with {} near 0", c.stopped, c.speed.label()));
    }
    if c.missing > 0 {
        left_out.push(format!("{} without it", c.missing));
    }
    ui.horizontal(|ui| {
        if !left_out.is_empty() {
            let text = format!("Left out of {} FFT segments: {}.", c.total, left_out.join(", "));
            ui.label(RichText::new(text).small().weak());
        }
        if !current {
            ui.spinner();
        }
    });

    let db = ss.opts.db;
    let tex_key = (*shown_key, db);
    if state.tex.as_ref().is_none_or(|t| t.0 != tex_key) {
        let img = spectrogram_image(&c.grid, c.colors.as_ref().unwrap_or(&c.grid), db, c.display);
        // (nearest: smoothing would bleed the blank steps into their neighbors)
        let tex = ui.ctx().load_texture("campbell-tex", img, egui::TextureOptions::NEAREST);
        state.tex = Some((tex_key, tex));
    }
    let Some((_, tex)) = &state.tex else { return };
    let (unit, per_hz, speed_unit) = (view.unit, view.per_hz, c.speed.unit());
    let at_cursor = st.shared.cursor_t.and_then(|t| c.track.at(t - c.off));
    // Throttle and RPM have their own plots (and zoom).
    Plot::new(("campbell", speed_unit))
        .x_axis_label(format!("{} ({speed_unit})", c.speed.label()))
        .y_axis_label(unit)
        .x_axis_formatter(|m, _| logcore::fmt_sig(m.value, 4))
        .y_axis_formatter(move |m, _| logcore::fmt_sig(m.value * per_hz, 3))
        .label_formatter(move |pos| {
            let (egui_plot::HoverPosition::Elsewhere { position: p }
            | egui_plot::HoverPosition::NearDataPoint { position: p, .. }) = pos;
            Some(hover_text(p.x, p.y, speed_unit, unit, per_hz))
        })
        .show_wheel_zoomable(ui, |pu| {
            if view.fit {
                pu.set_auto_bounds(egui::Vec2b::TRUE);
            }
            let g = &c.grid;
            let center = PlotPoint::new(0.5 * (g.t0 + g.t1), 0.5 * g.f_top);
            pu.add(PlotImage::new("spectra", tex.id(), center, egui::vec2((g.t1 - g.t0) as f32, g.f_top as f32)));
            if ss.opts.campbell_notches {
                for l in &c.lines {
                    let [r, gr, b] = NOTCH_LINES[l.notch % NOTCH_LINES.len()];
                    let col = Color32::from_rgba_unmultiplied(r, gr, b, 190);
                    let name = format!("N{} {}×", l.notch + 1, l.harmonic);
                    let seen: Vec<[f64; 2]> =
                        l.pts.iter().map(|p| if p[1] < g.f_top { *p } else { [f64::NAN; 2] }).collect();
                    for run in crate::util::gap_runs(&seen) {
                        // One step alone is as wide as the step.
                        let run = match run {
                            [p] => {
                                let half = 0.5 * (g.t1 - g.t0) / g.width as f64;
                                vec![[p[0] - half, p[1]], [p[0] + half, p[1]]]
                            }
                            r => r.to_vec(),
                        };
                        pu.add(Line::new(name.clone(), PlotPoints::from(run)).color(col).width(1.25));
                    }
                }
            }
            if let Some(v) = at_cursor {
                pu.add(
                    VLine::new("speed at the cursor", v)
                        .color(Color32::from_rgba_unmultiplied(255, 220, 120, 200))
                        .width(1.5),
                );
            }
        });
}

/// The speed and frequency pointed at, and the frequency as a multiple of the speed.
fn hover_text(x: f64, hz: f64, speed_unit: &str, unit: &str, per_hz: f64) -> String {
    let at = format!("{} {speed_unit}  {} {unit}", logcore::fmt_sig(x, 4), logcore::fmt_sig(hz * per_hz, 4));
    if speed_unit == "RPM" && x > 0.0 && hz > 0.0 {
        format!("{at}  ({:.2}× the speed)", hz * 60.0 / x)
    } else {
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40 s of gyro at 1 kHz: a tone at 3× the motor speed, which steps up from 2400 to 4200
    /// RPM, and a resonance at 60 Hz. Two ESCs, 300 RPM either side of that speed.
    fn log() -> Log {
        use logcore::{Column, FieldMeta, LogFormat, MsgTable};
        let mut log = Log::new(LogFormat::DataFlashBin);
        let mut add = |name: &str, instance: Option<i32>, field: &str, time: Vec<f64>, v: Vec<f64>| {
            let full = instance.map_or(name.to_string(), |i| format!("{name}[{i}]"));
            let table = MsgTable {
                name: full.clone(),
                base: name.into(),
                instance: instance.map(|i| i as _),
                fields: vec![FieldMeta { name: field.into(), ..Default::default() }],
                columns: vec![Column::Num(v)],
                time,
            };
            log.messages.insert(full, table);
        };
        let rpm = |t: f64| 2400.0 + 600.0 * (t / 10.0).floor().min(3.0);
        let t: Vec<f64> = (0..40_000).map(|i| i as f64 * 1e-3).collect();
        let tau = std::f64::consts::TAU;
        let v = t.iter().map(|&t| (tau * 3.0 * rpm(t) / 60.0 * t).sin() + 0.5 * (tau * 60.0 * t).sin()).collect();
        add("GYR", None, "GyrX", t, v);
        // The first starts 5 s late: until then the second alone is the average.
        let et: Vec<f64> = (0..=400).map(|i| i as f64 * 0.1).collect();
        let e0 = et.iter().map(|&t| if t < 5.0 { f64::NAN } else { rpm(t) - 300.0 }).collect();
        add("ESC", Some(0), "RPM", et.clone(), e0);
        add("ESC", Some(1), "RPM", et.clone(), et.iter().map(|&t| rpm(t) + 300.0).collect());
        log.t_max = 40.0;
        log
    }

    fn job(log: Log, speed: Option<Speed>, display: SpecDisplay) -> Job {
        let g = &log.messages["GYR"];
        let sp = spectrum(&g.time, &g.num("GyrX").unwrap(), 0.0, 40.0, 1024).unwrap();
        let cfg = NotchConfig {
            enabled: true,
            mode: NotchMode::Esc,
            ref_val: 1.0,
            freq_hz: 20.0,
            bw_hz: 10.0,
            att_db: 40.0,
            harmonics: 0b100,
            ..Default::default()
        };
        let filter = FilterConfig { gyro_lpf_hz: 0.0, notches: vec![cfg.clone()] };
        let bank = filter.bank(1000.0);
        let track = crate::filter_sim::tracking(&log, &cfg, 0.0, 40.0).unwrap();
        let tracks = Tracks::new(vec![Ok(track.clone())], Arc::new(std::array::from_fn(|_| None)));
        let tl = Arc::new(build_timelines(&filter, &bank, &tracks, 400.0));
        Job {
            results: Arc::new(vec![Ok(sp)]),
            series: 0,
            reference: None,
            log: Arc::new(log),
            off: 0.0,
            speed,
            esc_mask: 0,
            notches: vec![Some(Notch { filter: bank.notches[0].clone().unwrap(), freq_hz: 20.0, track })],
            filters: Some(Filters { filter, bank, tl, fs: 1000.0, nef: None, rate_hz: 400.0 }),
            display,
        }
    }

    /// The largest value of a grid column near `hz`.
    fn near(g: &SpecGrid, rpm: f64, hz: f64) -> f32 {
        let x = ((rpm - g.t0) / (g.t1 - g.t0) * g.width as f64) as usize;
        let row = |hz: f64| ((hz / g.f_top * g.height as f64) as usize).min(g.height - 1);
        (row(hz - 4.0)..=row(hz + 4.0)).map(|r| g.vals[r * g.width + x]).fold(f32::NAN, f32::max)
    }

    #[test]
    fn motor_noise_follows_the_speed_and_a_resonance_does_not() {
        let speed = Speed::Field("ESC[1]".into(), "RPM".into());
        let c = compute(&job(log(), Some(speed), SpecDisplay::Raw)).unwrap();
        assert_eq!((c.missing, c.stopped), (0, 0));
        for rpm in [2400.0, 3000.0, 3600.0, 4200.0] {
            let (x, tone) = (rpm + 300.0, 3.0 * rpm / 60.0);
            assert!((near(&c.grid, x, tone) - 1.0).abs() < 0.2, "{rpm}: {}", near(&c.grid, x, tone));
            assert!((near(&c.grid, x, 60.0) - 0.5).abs() < 0.1, "{rpm}: {}", near(&c.grid, x, 60.0));
            assert!(near(&c.grid, x, tone + 25.0) < 0.05);
        }
        // Speeds never flown stay blank.
        assert!(near(&c.grid, 3000.0, 60.0).is_nan());
    }

    /// The notch's line is where the noise is, and the estimate after the filters loses it.
    #[test]
    fn the_notch_line_and_the_estimate_agree() {
        let speed = Some(Speed::EscAverage);
        let raw = compute(&job(log(), speed.clone(), SpecDisplay::Raw)).unwrap();
        let cut = compute(&job(log(), speed.clone(), SpecDisplay::Filtered)).unwrap();
        let depth = compute(&job(log(), speed, SpecDisplay::Attenuation)).unwrap();
        assert_eq!(raw.lines.len(), 1);
        assert_eq!(raw.lines[0].harmonic, 3);
        for rpm in [3000.0, 3600.0, 4200.0] {
            let hz = 3.0 * rpm / 60.0;
            let p = raw.lines[0].pts.iter().min_by(|a, b| (a[0] - rpm).abs().total_cmp(&(b[0] - rpm).abs())).unwrap();
            assert!((p[1] - hz).abs() < 2.0, "{rpm}: {p:?}");
            assert!(near(&cut.grid, rpm, hz) < 0.15 * near(&raw.grid, rpm, hz), "{}", near(&cut.grid, rpm, hz));
            assert!(near(&cut.grid, rpm, 60.0) > 0.4, "the resonance stays");
            assert!(near(&depth.grid, rpm, 10.0) > -1.0);
        }
        assert!(cut.colors.is_some(), "colored on the scale before the filters");
    }

    /// The series before the filters sets the colors over the same speeds, whatever its rate:
    /// its steps are then wider or narrower than those drawn.
    #[test]
    fn the_color_scale_covers_the_speeds_at_another_rate() {
        for (drawn, reference) in [(4, 1), (1, 4)] {
            let mut j = job(log(), None, SpecDisplay::Raw);
            let g = &j.log.messages["GYR"];
            let v = g.num("GyrX").unwrap();
            let every = |n: usize| {
                let (t, v): (Vec<f64>, Vec<f64>) = g.time.iter().copied().zip(v.iter().copied()).step_by(n).unzip();
                spectrum(&t, &v, 0.0, 40.0, 1024)
            };
            j.results = Arc::new(vec![every(drawn), every(reference)]);
            j.reference = Some(1);
            let c = compute(&j).unwrap();
            let colors = c.colors.expect("the reference's own grid");
            for rpm in [3000.0, 3600.0, 4200.0] {
                // The resonance: the tone is above what 250 Hz holds.
                let peak = near(&colors, rpm, 60.0);
                assert!((peak - 0.5).abs() < 0.1, "{drawn} from {reference}, {rpm} RPM: {peak}");
            }
        }
    }

    /// Averaging the steps by their segments gives the FFT view's spectrum back.
    #[test]
    fn the_steps_hold_all_the_power() {
        let j = job(log(), None, SpecDisplay::Raw);
        let sp = j.results[0].as_ref().unwrap();
        let track = SpeedTrack::load(&j.log, &Speed::EscAverage, 0);
        let steps = Steps::new(sp, &Speed::EscAverage, |t| track.at(t));
        let mut power = vec![0.0; sp.freq.len()];
        for &i in steps.by_step.values().flatten() {
            power.iter_mut().zip(&sp.segs[i].power).for_each(|(a, p)| *a += *p as f64);
        }
        for (a, b) in sp.amp.iter().zip(sp.amp_from_power(&power)) {
            assert!((a - b).abs() < 1e-4 * a.max(1e-3), "{a} against {b}");
        }
    }

    #[test]
    fn speeds_are_read_with_their_gaps_and_glitches() {
        let log = log();
        let names: Vec<String> = speeds(&log).iter().map(Speed::label).collect();
        assert_eq!(names, ["ESC average", "ESC[0].RPM", "ESC[1].RPM"]);
        let avg = SpeedTrack::load(&log, &Speed::EscAverage, 0);
        assert_eq!(avg.at(2.0), Some(2700.0), "one ESC reporting");
        assert_eq!(avg.at(7.0), Some(2400.0));
        assert_eq!(SpeedTrack::load(&log, &Speed::EscAverage, 0b10).at(7.0), Some(2700.0), "the notch's ESCs");
        let s =
            Samples::new(&[0.0, 0.5, 1.0, 1.5, 4.0], [3200.0, 630_933.0, 3233.0, -3300.0, 3000.0].into_iter(), true);
        assert!((s.at(0.5).unwrap() - 3216.5).abs() < 1e-6, "a glitch: {:?}", s.at(0.5));
        assert_eq!(s.at(1.5), Some(3300.0), "a reversed motor");
        assert_eq!((s.at(3.0), s.at(-1.0), s.at(5.0)), (None, None, None));
        assert_eq!(hover_text(6000.0, 300.0, "RPM", "Hz", 1.0), "6000 RPM  300 Hz  (3.00× the speed)");
    }

    #[test]
    fn a_speed_that_never_turns_is_passed_over() {
        let mut l = log();
        for i in 0..2 {
            let t = l.messages.get_mut(&format!("ESC[{i}]")).unwrap();
            t.columns = vec![logcore::Column::Num(vec![0.0; t.time.len()])];
        }
        let mut t = l.messages["ESC[0]"].clone();
        (t.name, t.base, t.instance) = ("CTUN".into(), "CTUN".into(), None);
        t.fields[0].name = "ThO".into();
        t.columns = vec![logcore::Column::Num(vec![0.35; t.time.len()])];
        l.messages.insert("CTUN".into(), t);
        let c = compute(&job(l.clone(), None, SpecDisplay::Raw)).unwrap();
        assert_eq!(c.speed, Speed::Throttle);
        assert!((c.grid.t0, c.grid.t1) == (34.5, 35.5), "{} {}", c.grid.t0, c.grid.t1);
        let e = compute(&job(l, Some(Speed::EscAverage), SpecDisplay::Raw)).err().unwrap();
        assert!(e.contains("0 throughout"), "{e}");
    }
}
