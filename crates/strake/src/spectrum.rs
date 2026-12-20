//! Spectrum pane: the frequency content of the active plot's series over a time range the
//! user chooses by zooming the plots. A plain view: it draws the spectrum and reads out
//! values, and draws no conclusions.

use crate::state::{AppState, LogId, LogKey};
use crate::util::series_color;
use egui::{Color32, RichText};
use egui_plot::{Line, Plot, PlotPoints};
use std::sync::Arc;

/// A series shown in a plot, as the spectrum pane needs it.
#[derive(Clone, PartialEq)]
pub struct Source {
    pub log: LogId,
    pub expr: String,
    pub name: String,
    pub color: Color32,
}

#[derive(Clone, Copy, PartialEq)]
struct Options {
    /// Samples per FFT segment (a power of two).
    segment: usize,
    db: bool,
    log_freq: bool,
    /// Frequencies read in revolutions per minute (Hz × 60), to set peaks against motor
    /// or propeller speed. Only the labels change: the view keeps its zoom.
    rpm: bool,
}

pub struct SpectrumState {
    /// A time range kept while the plots move on.
    held: Option<(f64, f64)>,
    opts: Options,
    /// The last result, shown until a newer one is ready.
    shown: Option<Computed>,
    /// A wanted result and when it was first wanted: computing starts once the range has
    /// held still briefly, not on every frame of a zoom or pan.
    wanted: Option<(CacheKey, std::time::Instant)>,
    /// A result being computed on a worker thread.
    job: Option<(CacheKey, std::sync::mpsc::Receiver<Computed>)>,
    /// Fit the view to the whole spectrum next frame (the Fit button).
    fit: bool,
    /// What the view last showed: the result's key and the dB / log-frequency settings.
    shown_as: Option<(CacheKey, bool, bool)>,
    /// A PNG to save, and frames to wait first (for the file dialog to be gone from the
    /// screen).
    png: Option<(std::path::PathBuf, u8)>,
}

/// Spectra and what they were computed from.
struct Computed {
    key: CacheKey,
    sources: Vec<Source>,
    range: (f64, f64),
    results: Vec<Result<Spectrum, String>>,
}

impl Default for SpectrumState {
    fn default() -> Self {
        SpectrumState {
            held: None,
            opts: Options { segment: 1024, db: false, log_freq: false, rpm: false },
            shown: None,
            wanted: None,
            job: None,
            fit: false,
            shown_as: None,
            png: None,
        }
    }
}

/// How long the range must hold still before a new spectrum is computed.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

type CacheKey = (Vec<(LogKey, String)>, (u64, u64), usize);

/// One series' spectrum.
pub struct Spectrum {
    /// Frequencies, Hz.
    pub freq: Vec<f64>,
    /// Amplitude at each frequency, in the series' units (a sine of amplitude A reads A).
    pub amp: Vec<f64>,
    /// Sample rate used, Hz.
    pub rate: f64,
    /// Segments averaged.
    pub segments: usize,
    /// Samples in the range.
    pub samples: usize,
    /// Stretches of samples without a gap (IMU batch samples come in bursts).
    pub runs: usize,
}

const SEGMENTS: [usize; 7] = [128, 256, 512, 1024, 2048, 4096, 8192];

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let in_plot = st.shared.active_plot.and_then(|id| st.plot_sources.get(&id)).cloned().unwrap_or_default();
    let sources = in_plot.clone();
    let ss = &mut st.spectrum;
    let live = st.shared.view_x;
    ui.horizontal_wrapped(|ui| {
        let mut hold = ss.held.is_some();
        if ui
            .checkbox(&mut hold, "Hold range")
            .on_hover_text("Keep this time range while the plots are zoomed or panned elsewhere")
            .changed()
        {
            ss.held = if hold { live } else { None };
        }
        egui::ComboBox::from_id_salt("fft-seg")
            .selected_text(format!("{} samples", ss.opts.segment))
            .show_ui(ui, |ui| {
                for n in SEGMENTS {
                    ui.selectable_value(&mut ss.opts.segment, n, format!("{n} samples"));
                }
            })
            .response
            .on_hover_text(
                "Segment length: longer gives finer frequency steps, shorter averages more segments (less noise)",
            );
        ui.toggle_value(&mut ss.opts.db, "dB").on_hover_text("Amplitude in decibels (20·log10)");
        ui.toggle_value(&mut ss.opts.log_freq, "Log frequency");
        ui.toggle_value(&mut ss.opts.rpm, "RPM")
            .on_hover_text("Frequencies in revolutions per minute (Hz × 60), to compare peaks with motor speed");
        if ui
            .button("Fit")
            .on_hover_text("Show the whole spectrum, undoing zoom and pan (or double-click it)")
            .clicked()
        {
            ss.fit = true;
        }
        // No hover text: a tooltip would be in the picture. Nothing to save until a spectrum
        // is shown (a click then would save one later, unasked).
        if ui.add_enabled(ss.shown.is_some(), egui::Button::new("PNG…")).clicked() {
            ss.png = crate::plot_export::save_dialog("spectrum", "PNG image", "png").map(|p| (p, 2));
        }
    });
    let Some((t0, t1)) = ss.held.or(live) else {
        ui.label(RichText::new("Open a log and plot something.").weak());
        return;
    };
    if sources.is_empty() {
        ui.label(
            RichText::new("Shows the series of the active plot (● in its tab) over the plots' time range.").weak(),
        );
        return;
    }

    let key: CacheKey = (
        sources.iter().filter_map(|s| Some((st.log(s.log)?.key(), s.expr.clone()))).collect(),
        (t0.to_bits(), t1.to_bits()),
        st.spectrum.opts.segment,
    );
    update(ui.ctx(), st, key, &sources, (t0, t1));
    // How the view follows: new axes (dB, log frequency) or Fit show everything; a new
    // result refits the amplitudes but keeps a frequency zoom, so a band stays in view
    // while the time range moves.
    let ss = &mut st.spectrum;
    let (db, log_freq) = (ss.opts.db, ss.opts.log_freq);
    let (fit_all, fit_y) = match (&ss.shown, &ss.shown_as) {
        (None, _) => (false, false),
        (Some(c), last) => {
            let scale_changed = last.as_ref().is_none_or(|l| (l.1, l.2) != (db, log_freq));
            let data_changed = last.as_ref().is_none_or(|l| l.0 != c.key);
            if scale_changed || data_changed {
                ss.shown_as = Some((c.key.clone(), db, log_freq));
            }
            (std::mem::take(&mut ss.fit) || scale_changed, data_changed)
        }
    };
    let ss = &st.spectrum;
    let busy = ss.job.is_some() || ss.wanted.is_some();
    let Some(Computed { sources: computed, range: (t0, t1), results, .. }) = &ss.shown else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Computing…");
        });
        return;
    };
    let (t0, t1) = (*t0, *t1);
    let dark = ui.visuals().dark_mode;
    // Names and colors as the plot has them now: a series recolored or renamed there
    // changes here at once, without computing again.
    // Matched by position first: the same expression plotted twice is two series.
    let same = |l: &Source, c: &Source| l.log == c.log && l.expr == c.expr;
    let sources: Vec<Source> = computed
        .iter()
        .enumerate()
        .map(|(k, c)| {
            in_plot.get(k).filter(|l| same(l, c)).or_else(|| in_plot.iter().find(|l| same(l, c))).unwrap_or(c).clone()
        })
        .collect();
    // An exported image starts here: the range and sample rates, then the spectrum.
    let image_top = ui.cursor().top();

    // Which range and how it was sampled, per series.
    ui.horizontal_wrapped(|ui| {
        let held = if ss.held.is_some() { " (held)" } else { "" };
        if busy {
            ui.spinner();
        }
        ui.label(
            RichText::new(format!("{} – {}{held}", crate::util::fmt_time(t0), crate::util::fmt_time(t1))).monospace(),
        );
        for (s, r) in sources.iter().zip(results) {
            let text = match r {
                Ok(sp) => format!(
                    "{}: {} Hz rate, {} samples{}, {} segment{}",
                    s.name,
                    logcore::fmt_sig(sp.rate, 4),
                    sp.samples,
                    if sp.runs > 1 { format!(" in {} bursts", sp.runs) } else { String::new() },
                    sp.segments,
                    if sp.segments == 1 { "" } else { "s" }
                ),
                Err(e) => format!("{}: {e}", s.name),
            };
            let c = if r.is_ok() { series_color(s.color, dark) } else { ui.visuals().error_fg_color };
            ui.label(RichText::new(text).small().color(c));
        }
    });

    let to_y = move |a: f64| if db { 20.0 * a.max(1e-12).log10() } else { a };
    let to_x = move |f: f64| if log_freq { f.log10() } else { f };
    // The plot's x stays in Hz; RPM only relabels it.
    let (unit, per_hz) = if ss.opts.rpm { ("RPM", 60.0) } else { ("Hz", 1.0) };
    let from_x = move |x: f64| per_hz * if log_freq { 10f64.powf(x) } else { x };
    let plot = Plot::new("spectrum")
        .x_axis_label(if log_freq { format!("{unit} (log)") } else { unit.to_string() })
        .y_axis_label(if db { "dB" } else { "amplitude" })
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .label_formatter(move |pos| match pos {
            egui_plot::HoverPosition::NearDataPoint { plot_name, position, .. } => {
                let f = logcore::fmt_sig(from_x(position.x), 4);
                let y = if db { format!("{:.1} dB", position.y) } else { logcore::fmt_sig(position.y, 4) };
                Some(format!("{plot_name}\n{f} {unit}  {y}"))
            }
            egui_plot::HoverPosition::Elsewhere { position } => {
                Some(format!("{} {unit}", logcore::fmt_sig(from_x(position.x), 4)))
            }
        })
        .allow_scroll(false);
    plot.show(ui, |pu| {
        if fit_all {
            pu.set_auto_bounds(egui::Vec2b::TRUE);
        } else if fit_y {
            let x = pu.auto_bounds().x;
            pu.set_auto_bounds(egui::Vec2b::new(x, true));
        }
        for (s, r) in sources.iter().zip(results) {
            let Ok(sp) = r else { continue };
            // The DC bin is skipped: the mean is removed, and log axes can't show 0 Hz.
            let pts: Vec<[f64; 2]> = sp.freq.iter().zip(&sp.amp).skip(1).map(|(&f, &a)| [to_x(f), to_y(a)]).collect();
            pu.add(Line::new(s.name.clone(), PlotPoints::from(pts)).color(series_color(s.color, dark)).width(1.5));
        }
    });
    if let Some((path, wait)) = st.spectrum.png.take() {
        if wait > 0 {
            st.spectrum.png = Some((path, wait - 1));
            ui.ctx().request_repaint();
        } else {
            // Everything drawn from the info line down, axes included, with a small margin.
            let drawn = ui.min_rect();
            let rect = egui::Rect::from_x_y_ranges(drawn.x_range(), image_top..=drawn.bottom()).expand(3.0);
            let rect = rect.intersect(ui.clip_rect());
            crate::plot_export::save_png(st, rect, path);
        }
    }
}

/// Bring the shown spectra up to `key`: collect a finished job, and start a new one once
/// the wanted range has held still for `SETTLE` (at once when nothing is shown yet).
fn update(ctx: &egui::Context, st: &mut AppState, key: CacheKey, sources: &[Source], range: (f64, f64)) {
    let ss = &mut st.spectrum;
    if let Some((_, rx)) = &ss.job {
        match rx.try_recv() {
            Ok(done) => {
                ss.shown = Some(done);
                ss.job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ss.job = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
    let shown = ss.shown.as_ref().is_some_and(|c| c.key == key);
    let running = ss.job.as_ref().is_some_and(|j| j.0 == key);
    if shown || running {
        ss.wanted = None;
        return;
    }
    let now = std::time::Instant::now();
    let since = match &ss.wanted {
        Some((k, t)) if *k == key => *t,
        _ => {
            ss.wanted = Some((key.clone(), now));
            now
        }
    };
    let waited = now.duration_since(since);
    if ss.shown.is_some() && waited < SETTLE {
        ctx.request_repaint_after(SETTLE - waited);
        return;
    }
    // The series' data (evaluated here, shared with the plots), then the FFTs off this thread.
    let seg = ss.opts.segment;
    let data: Vec<Result<Arc<crate::state::CachedSeries>, String>> = sources
        .iter()
        .map(|s| st.log_mut(s.log).ok_or_else(|| "log closed".to_string()).and_then(|l| l.series(&s.expr)))
        .collect();
    let (tx, rx) = std::sync::mpsc::channel();
    let (job_key, sources, ctx) = (key.clone(), sources.to_vec(), ctx.clone());
    std::thread::spawn(move || {
        let results = crate::util::guarded("The spectrum", || {
            Ok(data
                .iter()
                .map(|d| {
                    d.as_ref()
                        .map_err(Clone::clone)
                        .and_then(|cs| spectrum(&cs.time, &cs.values, range.0, range.1, seg))
                })
                .collect())
        })
        .unwrap_or_else(|e| sources.iter().map(|_| Err(e.clone())).collect());
        let _ = tx.send(Computed { key: job_key, sources, range, results });
        ctx.request_repaint();
    });
    let ss = &mut st.spectrum;
    ss.job = Some((key, rx));
    ss.wanted = None;
}

/// The amplitude spectrum of the samples with `t0 <= time <= t1`: resampled evenly at the
/// median sample rate (linear interpolation), mean removed, then Welch's average over
/// Hann-windowed segments of `segment` samples (half overlapping).
///
/// A gap (more than a few sample steps without data) splits the samples into runs that are
/// analyzed separately and averaged together, so bursts such as IMU batch samples give the
/// spectrum of what was sampled, not of straight lines drawn across the gaps. If no run is
/// as long as a segment, the longest runs are analyzed whole, padded with zeros to a power
/// of two.
pub fn spectrum(time: &[f64], values: &[f64], t0: f64, t1: f64, segment: usize) -> Result<Spectrum, String> {
    let i0 = time.partition_point(|&t| t < t0);
    let i1 = time.partition_point(|&t| t <= t1);
    // Valid samples in time order (a time going backwards, or repeating, is dropped).
    let mut t: Vec<f64> = Vec::with_capacity(i1.saturating_sub(i0));
    let mut v: Vec<f64> = Vec::with_capacity(t.capacity());
    for i in i0..i1 {
        if values[i].is_finite() && time[i].is_finite() && t.last().is_none_or(|&last| time[i] > last) {
            t.push(time[i]);
            v.push(values[i]);
        }
    }
    if t.len() < 16 {
        return Err("too few samples in this range".into());
    }
    let mut dt: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0.0).collect();
    if dt.is_empty() {
        return Err("no time between samples".into());
    }
    let mid = dt.len() / 2;
    let step = *dt.select_nth_unstable_by(mid, f64::total_cmp).1;

    // Runs of samples, split at gaps, each as (first, last) index and its even sample count.
    // Counted in floating point first: a tiny step (or a huge span) must not overflow.
    const MAX_SAMPLES: f64 = 4_000_000.0;
    let too_many = || "too many samples: zoom in to a shorter time range".to_string();
    let gap = 4.0 * step;
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    let mut total = 0.0;
    let mut first = 0;
    for i in 1..=t.len() {
        if i == t.len() || t[i] - t[i - 1] > gap {
            // Rounded: a burst whose rate is a hair above the median must not lose its
            // last sample (and with it a whole segment).
            let n = ((t[i - 1] - t[first]) / step).round() + 1.0;
            total += n;
            if total.is_nan() || total > MAX_SAMPLES {
                return Err(too_many());
            }
            runs.push((first, i - 1, n as usize));
            first = i;
        }
    }
    let longest = runs.iter().map(|r| r.2).max().unwrap_or(0);
    if longest < 16 {
        return Err("too few samples without a gap in this range".into());
    }
    // Window length and FFT size: a full segment; or, with no run that long, the whole of
    // the longest runs, padded. "Longest" allows for clock drift: bursts of one length can
    // differ by a sample or two, and the window is the shortest of those within 2%.
    let (win_len, seg) = if longest >= segment {
        (segment, segment)
    } else {
        let near = runs.iter().map(|r| r.2).filter(|&n| n as f64 >= 0.98 * longest as f64).min().unwrap_or(longest);
        (near, longest.next_power_of_two())
    };
    let window: Vec<f64> =
        (0..win_len).map(|k| 0.5 - 0.5 * (std::f64::consts::TAU * k as f64 / win_len as f64).cos()).collect();
    let gain: f64 = window.iter().sum();
    let bins = seg / 2 + 1;
    let mut power = vec![0.0; bins];
    let mut segments = 0;
    let mut used_runs = 0;
    let hop = (win_len / 2).max(1);
    let (mut re, mut im) = (vec![0.0; seg], vec![0.0; seg]);
    let mut even = Vec::new();
    for &(a, b, n) in &runs {
        if n < win_len {
            continue; // shorter than a window: too short to say anything at these frequencies
        }
        // This run resampled evenly, its mean removed.
        even.clear();
        let mut j = a;
        for k in 0..n {
            let x = t[a] + k as f64 * step;
            while j + 1 < b && t[j + 1] <= x {
                j += 1;
            }
            let f = if b > j { ((x - t[j]) / (t[j + 1] - t[j])).clamp(0.0, 1.0) } else { 0.0 };
            let next = if b > j { v[j + 1] } else { v[j] };
            even.push(v[j] + (next - v[j]) * f);
        }
        let mean = even.iter().sum::<f64>() / n as f64;
        even.iter_mut().for_each(|x| *x -= mean);
        used_runs += 1;
        let mut start = 0;
        while start + win_len <= n {
            re.iter_mut().for_each(|x| *x = 0.0);
            im.iter_mut().for_each(|x| *x = 0.0);
            for (k, w) in window.iter().enumerate() {
                re[k] = even[start + k] * w;
            }
            fft(&mut re, &mut im);
            for (b, p) in power.iter_mut().enumerate() {
                *p += re[b] * re[b] + im[b] * im[b];
            }
            segments += 1;
            if win_len < segment {
                break; // a whole run, once
            }
            start += hop;
        }
    }
    // Single-sided amplitude: a sine of amplitude A peaks at A (DC and Nyquist aren't doubled).
    let amp = power
        .iter()
        .enumerate()
        .map(|(b, p)| {
            let a = (p / segments as f64).sqrt() / gain;
            if b == 0 || b == seg / 2 {
                a
            } else {
                2.0 * a
            }
        })
        .collect();
    let rate = 1.0 / step;
    let freq = (0..bins).map(|b| b as f64 * rate / seg as f64).collect();
    Ok(Spectrum { freq, amp, rate, segments, samples: t.len(), runs: used_runs })
}

/// In-place radix-2 FFT; the length must be a power of two.
fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -std::f64::consts::TAU / len as f64;
        let (wr, wi) = (ang.cos(), ang.sin());
        for s in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0, 0.0);
            for k in 0..len / 2 {
                let (a, b) = (s + k, s + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                (cr, ci) = (cr * wr - ci * wi, cr * wi + ci * wr);
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_matches_a_direct_transform() {
        let x: Vec<f64> = (0..16).map(|k| ((k * 7) % 5) as f64 - 1.5).collect();
        let (mut re, mut im) = (x.clone(), vec![0.0; 16]);
        fft(&mut re, &mut im);
        for b in 0..16 {
            let (mut r, mut i) = (0.0, 0.0);
            for (k, v) in x.iter().enumerate() {
                let a = -std::f64::consts::TAU * (b * k) as f64 / 16.0;
                r += v * a.cos();
                i += v * a.sin();
            }
            assert!((re[b] - r).abs() < 1e-9 && (im[b] - i).abs() < 1e-9, "bin {b}");
        }
    }

    #[test]
    fn a_sine_reads_its_frequency_and_amplitude() {
        // 3 units at 12.5 Hz plus an offset, sampled at 400 Hz with a little jitter.
        let time: Vec<f64> = (0..8000).map(|k| k as f64 / 400.0 + if k % 3 == 0 { 1e-4 } else { 0.0 }).collect();
        let values: Vec<f64> = time.iter().map(|t| 7.0 + 3.0 * (std::f64::consts::TAU * 12.5 * t).sin()).collect();
        let sp = spectrum(&time, &values, 2.0, 18.0, 1024).unwrap();
        assert!((sp.rate - 400.0).abs() < 1.0, "{}", sp.rate);
        assert!(sp.segments > 10);
        let (peak, amp) = sp.freq.iter().zip(&sp.amp).max_by(|a, b| a.1.total_cmp(b.1)).map(|(f, a)| (*f, *a)).unwrap();
        assert!((peak - 12.5).abs() <= sp.rate / 1024.0, "{peak}");
        // Hann scalloping loses up to ~15% between bins; 12.5 Hz falls on a bin here.
        assert!((amp - 3.0).abs() < 0.15, "{amp}");
        assert!(sp.amp[0] < 0.01, "mean removed");
    }

    #[test]
    fn repeated_backward_and_invalid_times_do_not_poison_the_result() {
        let mut time: Vec<f64> = (0..512).map(|k| k as f64 * 0.01).collect();
        time[100] = time[99]; // repeated
        time[200] = 0.5; // backwards
        time[300] = f64::NAN;
        time.push(time[511]); // repeated at the end
        let values: Vec<f64> = time.iter().map(|t| (std::f64::consts::TAU * 5.0 * t).sin()).collect();
        let sp = spectrum(&time, &values, 0.0, 10.0, 256).unwrap();
        assert!(sp.amp.iter().all(|a| a.is_finite()));
        // All the same time: an error, not NaN.
        assert!(spectrum(&[1.0; 64], &[0.0; 64], 0.0, 2.0, 256).is_err());
    }

    #[test]
    fn bursts_are_analyzed_without_their_gaps() {
        // Five bursts of 1024 samples at about 1 kHz (each a little off, as logged), 3 s
        // apart: a 40 Hz sine of amplitude 2 with a different offset in each burst.
        let mut time = Vec::new();
        let mut values = Vec::new();
        for b in 0..5 {
            let rate = 1000.0 + [0.0, 0.08, -0.1, 0.05, 0.0][b];
            for k in 0..1024 {
                let t = b as f64 * 3.0 + k as f64 / rate;
                time.push(t);
                values.push(b as f64 * 10.0 + 2.0 * (std::f64::consts::TAU * 40.0 * t).sin());
            }
        }
        let sp = spectrum(&time, &values, 0.0, 20.0, 1024).unwrap();
        assert_eq!((sp.runs, sp.segments), (5, 5), "one segment per burst, none across a gap");
        assert!((sp.rate - 1000.0).abs() < 0.2);
        let (peak, amp) = sp.freq.iter().zip(&sp.amp).max_by(|a, b| a.1.total_cmp(b.1)).map(|(f, a)| (*f, *a)).unwrap();
        assert!((peak - 40.0).abs() <= 1.0, "{peak}");
        assert!((amp - 2.0).abs() < 0.35, "{amp}");
        // The offsets between bursts don't leak in as low-frequency content.
        assert!(sp.amp[1..4].iter().all(|a| *a < 0.05), "{:?}", &sp.amp[..4]);
        // Longer segments than any burst: each burst whole, even one a sample short.
        let sp = spectrum(&time, &values, 0.0, 20.0, 4096).unwrap();
        assert_eq!((sp.runs, sp.segments, sp.freq.len()), (5, 5, 513));
        let short = |n: usize| time[..n].iter().chain(&time[1024..]).copied().collect::<Vec<_>>();
        let vals = |n: usize| values[..n].iter().chain(&values[1024..]).copied().collect::<Vec<_>>();
        let sp = spectrum(&short(1022), &vals(1022), 0.0, 20.0, 4096).unwrap();
        assert_eq!((sp.runs, sp.segments), (5, 5), "a burst two samples short still counts");
    }

    #[test]
    fn too_many_samples_once_resampled_are_refused() {
        // Steps of 1 and 3.5 ms in turn: one run (no step is a gap), but resampled at the
        // 1 ms median it would be about 4.7 million samples.
        let mut t = Vec::with_capacity(2_100_000);
        let mut x = 0.0;
        for k in 0..2_100_000 {
            t.push(x);
            x += if k % 2 == 0 { 1e-3 } else { 3.5e-3 };
        }
        let v = vec![1.0; t.len()];
        let r = spectrum(&t, &v, f64::NEG_INFINITY, f64::INFINITY, 1024);
        assert!(r.as_ref().is_err_and(|e| e.contains("too many")), "{:?}", r.map(|s| s.samples));
    }

    #[test]
    fn short_ranges_and_empty_ones() {
        let time: Vec<f64> = (0..100).map(|k| k as f64 * 0.01).collect();
        let values: Vec<f64> = time.iter().map(|t| (std::f64::consts::TAU * 10.0 * t).sin()).collect();
        let sp = spectrum(&time, &values, 0.0, 1.0, 1024).unwrap();
        assert_eq!((sp.segments, sp.freq.len()), (1, 65));
        assert!(spectrum(&time, &values, 5.0, 6.0, 1024).is_err());
    }
}
