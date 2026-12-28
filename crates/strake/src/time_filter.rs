//! The time filter (the plots' "Filter" menu): the stretches of each log in the flight
//! modes ticked, and where a condition is true. Tools that analyze the plots' time range
//! use only those stretches.
//!
//! The filter only chooses which results are kept: series, filters and step detection are
//! all worked out over the whole log, without gaps, and the filter then selects from them.
//! So a hidden stretch never resets a low-pass filter's state or shows up as a step.
//! Nothing is joined across hidden time either: lines break there, spectrum segments never
//! straddle it, and a stretch is analyzed on its own.
//!
//! Spans are `(start, end)` in seconds, sorted, not overlapping, and touching spans merged.

use std::sync::{Arc, Mutex, Weak};

use logcore::Log;

use crate::state::{AppState, LogId};

/// What the plots are limited to: flight modes, and a condition. Each log keeps the time
/// that passes both.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Filter {
    /// Flight modes, by name, in every log; empty for all.
    pub modes: Vec<String>,
    /// An expression, true (not 0) in the time kept, e.g. `GPS.Status >= 3`; empty for
    /// none. Like MAVExplorer's `condition`: at each moment, the last value of each field.
    pub condition: String,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.modes.is_empty() && self.condition.trim().is_empty()
    }

    /// The filter as a cache key: with a condition, the custom series' generation too, since
    /// editing one the condition uses changes the time kept.
    pub fn key(&self) -> FilterKey {
        let generation = if self.condition.trim().is_empty() { 0 } else { crate::custom::generation() };
        FilterKey(self.clone(), generation)
    }

    /// For a range pill, while the filter is on: the time kept, e.g.
    /// `LOITER only, where GPS.Status >= 3 (filter)`.
    pub fn note(&self) -> Option<String> {
        let modes = (!self.modes.is_empty()).then(|| format!("{} only", self.modes.join(", ")));
        let cond = self.condition.trim();
        let cond = (!cond.is_empty()).then(|| format!("where {cond}"));
        let parts: Vec<String> = modes.into_iter().chain(cond).collect();
        (!parts.is_empty()).then(|| format!("{} (filter)", parts.join(", ")))
    }
}

/// A [`Filter`] as results worked out under it are kept by: see [`Filter::key`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FilterKey(Filter, u64);

impl FilterKey {
    /// [`Filter::note`] of the filter the result was worked out under.
    pub fn note(&self) -> Option<String> {
        self.0.note()
    }
}

/// Set the filter's modes (empty: none). See [`set`].
pub fn set_modes(st: &mut AppState, modes: Vec<String>) {
    let f = Filter { modes, ..st.shared.filter.clone() };
    set(st, f);
}

/// The Filter menu's condition box: a menu's editor (its suggestions inline), whatever
/// builds it, [`Default`] included.
pub struct ConditionBox(pub crate::series_editor::RowEdit);

impl ConditionBox {
    /// The box holding `text`.
    pub fn new(text: &str) -> Self {
        Self(crate::series_editor::RowEdit::in_menu(text, "e.g. GPS.Status >= 3"))
    }
}

impl Default for ConditionBox {
    fn default() -> Self {
        Self::new("")
    }
}

/// Set the filter's condition (empty: none). See [`set`].
pub fn set_condition(st: &mut AppState, condition: &str) {
    st.shared.condition_draft = ConditionBox::new(condition.trim());
    let f = Filter { condition: condition.trim().to_string(), ..st.shared.filter.clone() };
    set(st, f);
}

/// Set the filter, and show the result: the plots zoom to the first to the last kept
/// stretch of every open log, values fitted, so the time axis doesn't stay on the whole
/// flight with most of it gone. Clearing it goes back to the time range shown before it
/// was set, if an open log still has time there (its log may have been closed since), else
/// to all of the open logs.
pub fn set(st: &mut AppState, filter: Filter) {
    if filter == st.shared.filter {
        return;
    }
    if st.shared.filter.is_empty() {
        st.shared.view_before_filter = st.shared.view_x;
    }
    st.shared.filter = filter;
    let span = if st.shared.filter.is_empty() {
        st.shared.view_before_filter.take().filter(|&v| overlaps_a_log(st, v))
    } else {
        st.logs
            .iter()
            .filter_map(|l| {
                let kept = shifted(&of_log(&st.shared.filter, &l.log)?, l.offset());
                extent(&kept, (f64::NEG_INFINITY, f64::INFINITY))
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    };
    match span {
        Some(s) => {
            st.shared.zoom(Some(s));
            st.shared.fit_gen += 1;
            st.shared.view_set = false;
        }
        None => st.fit_all_plots(),
    }
}

/// Whether some open log has time within `(t0, t1)` on the plots' timeline.
fn overlaps_a_log(st: &AppState, (t0, t1): (f64, f64)) -> bool {
    st.logs.iter().any(|l| l.log.t_min + l.offset() < t1 && l.log.t_max + l.offset() > t0)
}

/// The stretches of `log` the filter keeps, on the plots' timeline; `None` with no filter
/// for it (see [`of_log`]).
pub fn spans(st: &AppState, log: LogId) -> Option<Vec<(f64, f64)>> {
    let l = st.log(log)?;
    of_log(&st.shared.filter, &l.log).map(|s| shifted(&s, l.offset()))
}

/// The same for the log the panes show, in that log's own time (as the tuning tools and
/// Rows work).
pub fn current_spans(st: &AppState) -> Option<Vec<(f64, f64)>> {
    of_log(&st.shared.filter, &st.current_log()?.log)
}

/// The stretches of `log` that `filter` keeps, in the log's own time; `None` when it
/// filters nothing there. A log without flight modes isn't filtered by mode, and one the
/// condition can't be worked out for (a field it lacks) isn't filtered by the condition,
/// rather than left empty: [`condition_error`] says why.
pub fn of_log(filter: &Filter, log: &Arc<Log>) -> Option<Vec<(f64, f64)>> {
    let modes = of_modes(&filter.modes, log);
    let cond = condition_spans(&filter.condition, log).and_then(Result::ok);
    match (modes, cond) {
        (Some(m), Some(c)) => Some(intersect(&m, &c)),
        (Some(m), None) => Some(m),
        (None, Some(c)) => Some(c.to_vec()),
        (None, None) => None,
    }
}

/// Why the filter's condition can't be worked out for `log` (it then isn't filtered by it).
pub fn condition_error(filter: &Filter, log: &Arc<Log>) -> Option<String> {
    condition_spans(&filter.condition, log)?.err()
}

/// The stretches of `log` in `modes`, in the log's own time; `None` when `modes` is empty
/// or the log has no flight modes.
pub fn of_modes(modes: &[String], log: &Log) -> Option<Vec<(f64, f64)>> {
    if modes.is_empty() || log.modes.is_empty() {
        return None;
    }
    let mut out: Vec<(f64, f64)> = Vec::new();
    for g in crate::plot::mode_segments(log).into_iter().filter(|g| modes.contains(&g.name)) {
        match out.last_mut() {
            Some(last) if g.start <= last.1 => last.1 = last.1.max(g.end),
            _ => out.push((g.start, g.end)),
        }
    }
    Some(out)
}

type Kept = Result<Arc<Vec<(f64, f64)>>, String>;

/// Conditions worked out, by log (held weakly: a closed log's address is never mistaken
/// for another's), text and custom series generation. The plots ask for them every frame,
/// and the tools on their workers.
#[allow(clippy::type_complexity)]
static CONDITIONS: Mutex<Vec<(Weak<Log>, String, u64, Kept)>> = Mutex::new(Vec::new());

/// Entries kept in [`CONDITIONS`]: a few logs, each with the condition before a change.
const CONDITIONS_KEPT: usize = 16;

/// Where `condition` is true in `log` (its own time); `None` for an empty one.
fn condition_spans(condition: &str, log: &Arc<Log>) -> Option<Kept> {
    let condition = condition.trim();
    if condition.is_empty() {
        return None;
    }
    let generation = crate::custom::generation();
    let found = |c: &Vec<(Weak<Log>, String, u64, Kept)>| {
        c.iter()
            .find(|(l, s, g, _)| std::ptr::eq(l.as_ptr(), Arc::as_ptr(log)) && s == condition && *g == generation)
            .map(|e| e.3.clone())
    };
    if let Some(k) = found(&CONDITIONS.lock().unwrap_or_else(|e| e.into_inner())) {
        return Some(k);
    }
    // Worked out unlocked: another thread may do the same meanwhile, to the same result.
    let kept = condition_true(condition, log).map(Arc::new);
    let mut c = CONDITIONS.lock().unwrap_or_else(|e| e.into_inner());
    c.retain(|(l, ..)| l.strong_count() > 0);
    if c.len() >= CONDITIONS_KEPT {
        let _ = c.remove(0);
    }
    c.push((Arc::downgrade(log), condition.to_string(), generation, kept.clone()));
    Some(kept)
}

/// Whether `condition` can be worked out for `log`: it parses, and names fields `log` has
/// (none is read).
pub fn check(condition: &str, log: &Log) -> Result<(), String> {
    parsed(condition, log).map(|_| ())
}

/// `condition` parsed (custom series expanded), and the tables of the fields it reads.
fn parsed<'a>(condition: &str, log: &'a Log) -> Result<(expr::Expr, Vec<&'a logcore::MsgTable>), String> {
    let e = crate::custom::parse(condition).map_err(|e| e.to_string())?;
    if let Some(n) = e.names().into_iter().next() {
        return Err(expr::Error::UnknownName(n).to_string());
    }
    if let Some(f) = unknown_function(&e) {
        return Err(expr::Error::UnknownFunction(f.to_string()).to_string());
    }
    let mut tables: Vec<&logcore::MsgTable> = Vec::new();
    for (m, f) in e.fields() {
        let path = format!("{m}.{f}");
        let (t, _) = log
            .field_column(&path)
            .filter(|(_, c)| c.is_num())
            .ok_or_else(|| expr::Error::UnknownField(path).to_string())?;
        if !tables.iter().any(|x| std::ptr::eq(*x, t)) {
            tables.push(t);
        }
    }
    if tables.is_empty() {
        return Err("the condition names no field".into());
    }
    Ok((e, tables))
}

/// The first function `e` calls that Strake doesn't have.
fn unknown_function(e: &expr::Expr) -> Option<&str> {
    use expr::Expr;
    match e {
        Expr::Call(name, args) if !expr::FUNCTIONS.iter().any(|f| f.name == name) => Some(name),
        Expr::Call(_, args) => args.iter().find_map(unknown_function),
        Expr::Unary(_, a) => unknown_function(a),
        Expr::Bin(_, a, b) => unknown_function(a).or_else(|| unknown_function(b)),
        _ => None,
    }
}

/// Where `condition` is true (finite and not 0) in `log`. It is worked out at every row of
/// each message it reads, each field at its last value then; a result holds until the
/// next of those rows (the last until the log's end). As in MAVExplorer, there is nothing
/// before each message's first row.
fn condition_true(condition: &str, log: &Log) -> Result<Vec<(f64, f64)>, String> {
    let (e, tables) = parsed(condition, log)?;
    let time = match tables.as_slice() {
        [t] => t.time.to_vec(),
        _ => {
            let mut time: Vec<f64> = tables.iter().flat_map(|t| t.time.iter().copied()).collect();
            time.sort_by(f64::total_cmp);
            time.dedup();
            time
        }
    };
    let values = expr::eval_on(log, &e, &time).map_err(|e| e.to_string())?;
    Ok(true_spans(&time, &values, log.t_max))
}

/// The stretches where `values` (at `time`) are true: each from a true value's time to
/// just before the next value's (so that row isn't kept), the last to `end`.
fn true_spans(time: &[f64], values: &[f64], end: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    let mut start: Option<f64> = None;
    for (i, (&t, &v)) in time.iter().zip(values).enumerate() {
        let on = v.is_finite() && v != 0.0;
        match (on, start) {
            (true, None) => start = Some(t),
            (false, Some(a)) => {
                out.push((a, t.next_down().max(a)));
                start = None;
            }
            _ => {}
        }
        if i + 1 == time.len().min(values.len()) {
            if let Some(a) = start {
                out.push((a, end.max(a)));
            }
        }
    }
    out
}

/// The time in both `a` and `b` (each sorted, not overlapping); stretches that only touch
/// give nothing.
pub fn intersect(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        let lo = a[i].0.max(b[j].0);
        let hi = a[i].1.min(b[j].1);
        if hi > lo {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// `spans` moved by `dt` (a log's offset on the plots' timeline, or back). A stretch's end,
/// just before a row it leaves out, stays before that row moved: `b + dt` can round up to
/// it when `dt` is large.
pub fn shifted(spans: &[(f64, f64)], dt: f64) -> Vec<(f64, f64)> {
    spans
        .iter()
        .map(|&(a, b)| {
            let mut e = b + dt;
            while e - dt > b && e > a + dt {
                e = e.next_down();
            }
            (a + dt, e)
        })
        .collect()
}

/// The index of the first of `spans` (sorted, not overlapping) that ends at `t` or later.
fn first_ending_from(spans: &[(f64, f64)], t: f64) -> usize {
    spans.partition_point(|&(_, b)| b < t)
}

/// The parts of `spans` within `t0..=t1`.
pub fn clip(spans: &[(f64, f64)], (t0, t1): (f64, f64)) -> Vec<(f64, f64)> {
    spans[first_ending_from(spans, t0)..]
        .iter()
        .take_while(|&&(a, _)| a <= t1)
        .map(|&(a, b)| (a.max(t0), b.min(t1)))
        .filter(|(a, b)| b >= a)
        .collect()
}

/// The time range `range` with a filter applied: the kept stretches within it, or the
/// range itself without a filter. What tools that work over the plots' range analyze.
pub fn within(spans: Option<&[(f64, f64)]>, range: (f64, f64)) -> Vec<(f64, f64)> {
    match spans {
        Some(s) => clip(s, range),
        None => vec![range],
    }
}

/// From the start of the first kept stretch in `range` to the end of the last: what Fit
/// frames. `None` when nothing in `range` is kept.
pub fn extent(spans: &[(f64, f64)], range: (f64, f64)) -> Option<(f64, f64)> {
    let c = clip(spans, range);
    Some((c.first()?.0, c.last()?.1))
}

/// The hidden time within `t0..=t1`: what lies between the kept stretches (and before the
/// first, after the last).
pub fn gaps(spans: &[(f64, f64)], (t0, t1): (f64, f64)) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut t = t0;
    for &(a, b) in &spans[first_ending_from(spans, t0)..] {
        if a > t {
            out.push((t, a.min(t1)));
        }
        t = t.max(b);
        if t >= t1 {
            break;
        }
    }
    if t < t1 {
        out.push((t, t1));
    }
    out.retain(|(a, b)| b > a);
    out
}

/// `spans` to draw at `px` a pixel: those less than a pixel apart joined, then those still
/// narrower than a pixel left out. At most one a pixel, however many there are.
pub fn to_pixels(spans: &[(f64, f64)], px: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &(a, b) in spans {
        match out.last_mut() {
            Some(last) if a - last.1 < px => last.1 = b,
            _ => out.push((a, b)),
        }
    }
    out.retain(|(a, b)| b - a >= px);
    out
}

/// Whether `t` is in a kept stretch (always, without a filter).
pub fn shows(spans: Option<&[(f64, f64)]>, t: f64) -> bool {
    spans.is_none_or(|s| s.get(first_ending_from(s, t)).is_some_and(|&(a, _)| a <= t))
}

/// Whether some time between `a` and `b` is hidden by the filter.
pub fn hides_between(spans: Option<&[(f64, f64)]>, a: f64, b: f64) -> bool {
    let (a, b) = (a.min(b), a.max(b));
    spans.is_some_and(|s| !s.get(first_ending_from(s, a)).is_some_and(|&(s0, s1)| s0 <= a && b <= s1))
}

/// Where playback goes from `t`: `t` itself in kept time, else the start of the next kept
/// stretch (`None` when none is left).
pub fn next_shown(spans: Option<&[(f64, f64)]>, t: f64) -> Option<f64> {
    let Some(s) = spans else { return Some(t) };
    s.get(first_ending_from(s, t)).map(|&(a, _)| a.max(t))
}

/// Where playback going backward goes from `t`: `t` itself in kept time, else the end of the
/// kept stretch before it (`None` when none is left).
pub fn prev_shown(spans: Option<&[(f64, f64)]>, t: f64) -> Option<f64> {
    let Some(s) = spans else { return Some(t) };
    // The stretches starting by `t`; the last of them holds `t` or ends before it.
    s[..s.partition_point(|&(a, _)| a <= t)].last().map(|&(_, b)| b.min(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: [(f64, f64); 3] = [(10.0, 20.0), (30.0, 40.0), (50.0, 60.0)];

    #[test]
    fn clips_and_frames_the_kept_stretches() {
        assert_eq!(clip(&S, (15.0, 55.0)), vec![(15.0, 20.0), (30.0, 40.0), (50.0, 55.0)]);
        assert_eq!(clip(&S, (21.0, 29.0)), vec![]);
        assert_eq!(within(None, (1.0, 2.0)), vec![(1.0, 2.0)]);
        assert_eq!(extent(&S, (0.0, 45.0)), Some((10.0, 40.0)));
        assert_eq!(extent(&S, (21.0, 29.0)), None);
        assert_eq!(gaps(&S, (0.0, 70.0)), vec![(0.0, 10.0), (20.0, 30.0), (40.0, 50.0), (60.0, 70.0)]);
        assert_eq!(gaps(&S, (15.0, 35.0)), vec![(20.0, 30.0)]);
        assert_eq!(gaps(&S, (12.0, 18.0)), vec![]);
        assert_eq!(gaps(&[], (0.0, 5.0)), vec![(0.0, 5.0)]);
    }

    #[test]
    fn a_condition_holds_until_the_next_row() {
        let (t, v) = ([0.0, 1.0, 2.0, 3.0, 4.0, 5.0], [0.0, 1.0, 2.0, 0.0, f64::NAN, -1.0]);
        let s = true_spans(&t, &v, 10.0);
        assert_eq!(s, vec![(1.0, 3.0f64.next_down()), (5.0, 10.0)]);
        // The row where it turns false isn't kept; NaN (no value yet) isn't true.
        assert!(shows(Some(&s), 2.9) && !shows(Some(&s), 3.0) && !shows(Some(&s), 4.5));
        assert!(true_spans(&[], &[], 1.0).is_empty());
        assert_eq!(intersect(&S, &[(15.0, 35.0)]), vec![(15.0, 20.0), (30.0, 35.0)]);
    }

    /// As MAVExplorer's condition: a row of the plotted message is kept when the condition,
    /// with every field at its last value, is true then.
    #[test]
    fn a_condition_keeps_the_rows_mavexplorer_keeps() {
        let log = Arc::new(crate::test_logs::load(&crate::test_logs::dir().join("logs/copter.bin")));
        let get = |p: &str| {
            let s = expr::eval_str(&log, p).unwrap();
            (s.time, s.values)
        };
        let (t, roll) = get("ATT.Roll");
        let (gt, status) = get("GPS.Status");
        let status = expr::resample(&gt, &status, &t);
        for (cond, want) in [
            ("ATT.Roll > 0", Box::new(|i: usize| roll[i] > 0.0) as Box<dyn Fn(usize) -> bool>),
            ("ATT.Roll > 0 and GPS.Status >= 3", Box::new(|i: usize| roll[i] > 0.0 && status[i] >= 3.0)),
        ] {
            let f = Filter { condition: cond.into(), ..Default::default() };
            let kept = of_log(&f, &log).unwrap();
            let n = (0..t.len()).filter(|&i| want(i)).count();
            assert!(n > 10 && n < t.len() - 10, "{cond}: a test that keeps some rows, not all ({n})");
            for (i, &x) in t.iter().enumerate() {
                assert_eq!(shows(Some(&kept), x), want(i), "{cond} at {x}");
            }
        }
        // The rows pymavlink keeps (counted with mavutil.evaluate_condition, as MAVExplorer's
        // graphs do), of 988.
        for (cond, n) in [
            ("ATT.Roll > 0", 845),
            ("ATT.Roll>0 and GPS.Status>=3", 845),
            ("GPS.Spd>2", 318),
            ("ATT.Roll>0 and GPS.Spd>2", 238),
            ("GPS.Spd>2 or ATT.Pitch<-1", 380),
        ] {
            let kept = of_log(&Filter { condition: cond.into(), ..Default::default() }, &log).unwrap();
            assert_eq!((t.iter().filter(|&&x| shows(Some(&kept), x)).count(), t.len()), (n, 988), "{cond}");
        }
        // With modes too: the time in both.
        let modes = of_modes(&[log.modes[0].name.clone()], &log).unwrap();
        let f = Filter { modes: vec![log.modes[0].name.clone()], condition: "ATT.Roll > 0".into() };
        let cond = of_log(&Filter { condition: f.condition.clone(), ..Default::default() }, &log).unwrap();
        assert_eq!(of_log(&f, &log).unwrap(), intersect(&modes, &cond));
    }

    #[test]
    fn a_condition_a_log_cant_use_leaves_it_unfiltered() {
        let log = Arc::new(crate::test_logs::load(&crate::test_logs::dir().join("logs/copter.bin")));
        let f = Filter { condition: "NOPE.X > 0".into(), ..Default::default() };
        assert_eq!(of_log(&f, &log), None);
        assert!(condition_error(&f, &log).is_some_and(|e| e.contains("NOPE.X")));
        assert!(check("NOPE.X > 0", &log).is_err() && check("ATT.Roll >", &log).is_err());
        assert!(check("1 > 0", &log).is_err(), "no field");
        assert!(check("ATT.Roll > 0", &log).is_ok());
        let e = check("abs(foo(ATT.Roll)) > 0", &log).unwrap_err();
        assert!(e.contains("foo"), "{e}");
        assert_eq!(condition_error(&Filter::default(), &log), None);
    }

    /// Gaps to draw: those less than a pixel apart joined, then those under a pixel left out.
    #[test]
    fn gaps_a_pixel_at_a_time() {
        let g = [(0.0, 0.2), (0.5, 1.4), (3.0, 5.0), (9.0, 9.1)];
        assert_eq!(to_pixels(&g, 1.0), [(0.0, 1.4), (3.0, 5.0)]);
        // Many, flickering: one span.
        let many: Vec<(f64, f64)> = (0..10_000).map(|i| (i as f64 * 0.01, i as f64 * 0.01 + 0.005)).collect();
        assert_eq!(to_pixels(&many, 1.0).len(), 1);
    }

    /// A stretch's end stays before the row it leaves out, moved by a large offset.
    #[test]
    fn a_shifted_end_stays_before_the_next_row() {
        let (t, dt) = (0.3f64, 1.0e6);
        let s = shifted(&[(0.1, t.next_down())], dt);
        assert!(s[0].1 < t + dt, "{} vs {}", s[0].1, t + dt);
        assert!(!shows(Some(&s), t + dt));
        assert_eq!(shifted(&[(1.0, 2.0)], 10.0), [(11.0, 12.0)]);
    }

    /// Lookups by binary search agree with the stretches over many of them.
    #[test]
    fn lookups_over_many_stretches() {
        let s: Vec<(f64, f64)> = (0..1000).map(|i| (i as f64 * 10.0, i as f64 * 10.0 + 5.0)).collect();
        assert!(shows(Some(&s), 5000.0) && shows(Some(&s), 5005.0) && !shows(Some(&s), 5007.0));
        assert!(!shows(Some(&s), 99_999.0));
        assert_eq!(next_shown(Some(&s), 5007.0), Some(5010.0));
        assert!(!hides_between(Some(&s), 5001.0, 5004.0) && hides_between(Some(&s), 5004.0, 5011.0));
        assert_eq!(clip(&s, (5003.0, 5012.0)), [(5003.0, 5005.0), (5010.0, 5012.0)]);
        assert_eq!(gaps(&s, (5003.0, 5012.0)), [(5005.0, 5010.0)]);
    }

    #[test]
    fn hidden_time_is_found_and_skipped() {
        assert!(shows(Some(&S), 15.0) && !shows(Some(&S), 25.0) && shows(None, 25.0));
        assert!(!hides_between(Some(&S), 12.0, 18.0));
        assert!(hides_between(Some(&S), 18.0, 32.0));
        assert!(!hides_between(None, 18.0, 32.0));
        assert_eq!(next_shown(Some(&S), 15.0), Some(15.0));
        assert_eq!(next_shown(Some(&S), 25.0), Some(30.0));
        assert_eq!(next_shown(Some(&S), 61.0), None);
        assert_eq!(next_shown(None, 61.0), Some(61.0));
        // Backward: to the end of the stretch before.
        assert_eq!(prev_shown(Some(&S), 15.0), Some(15.0));
        assert_eq!(prev_shown(Some(&S), 30.0), Some(30.0));
        assert_eq!(prev_shown(Some(&S), 25.0), Some(20.0));
        assert_eq!(prev_shown(Some(&S), 61.0), Some(60.0));
        assert_eq!(prev_shown(Some(&S), 5.0), None);
        assert_eq!(prev_shown(None, 5.0), Some(5.0));
    }
}
