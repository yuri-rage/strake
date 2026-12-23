//! The mode filter (the plots' "Mode filter" menu): the stretches of each log in the flight
//! modes ticked. Tools that analyze the plots' time range use only those stretches.
//!
//! The filter only chooses which results are kept: series, filters and step detection are
//! all worked out over the whole log, without gaps, and the filter then selects from them.
//! So a hidden stretch never resets a low-pass filter's state or shows up as a step.
//! Nothing is joined across hidden time either: lines break there, spectrum segments never
//! straddle it, and a stretch is analyzed on its own.
//!
//! Spans are `(start, end)` in seconds, sorted, not overlapping, and touching spans merged.

use crate::state::{AppState, LogId};

/// Set the filter's modes (empty: none), and show the result: the plots zoom to the first
/// to the last kept stretch of every open log, values fitted, so the time axis doesn't
/// stay on the whole flight with most of it gone. Clearing it goes back to the time range
/// shown before it was set, if an open log still has time there (its log may have been
/// closed since), else to all of the open logs.
pub fn set(st: &mut AppState, modes: Vec<String>) {
    if modes == st.shared.mode_filter {
        return;
    }
    if st.shared.mode_filter.is_empty() {
        st.shared.view_before_filter = st.shared.view_x;
    }
    st.shared.mode_filter = modes;
    let span = if st.shared.mode_filter.is_empty() {
        st.shared.view_before_filter.take().filter(|&v| overlaps_a_log(st, v))
    } else {
        st.logs
            .iter()
            .filter_map(|l| {
                let kept = shifted(&of_log(&st.shared.mode_filter, &l.log)?, l.offset());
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

/// The stretches of `log` in the filter's modes, on the plots' timeline; `None` with no
/// filter, or for a log without flight modes (it isn't filtered, rather than left empty).
pub fn spans(st: &AppState, log: LogId) -> Option<Vec<(f64, f64)>> {
    let l = st.log(log)?;
    of_log(&st.shared.mode_filter, &l.log).map(|s| shifted(&s, l.offset()))
}

/// The same for the log the panes show, in that log's own time (as the tuning tools and
/// Rows work), `None` without a filter or modes.
pub fn current_spans(st: &AppState) -> Option<Vec<(f64, f64)>> {
    of_log(&st.shared.mode_filter, &st.current_log()?.log)
}

/// The stretches of `log` in `modes`, in the log's own time; `None` when `modes` is empty
/// or the log has no flight modes.
pub fn of_log(modes: &[String], log: &logcore::Log) -> Option<Vec<(f64, f64)>> {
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

/// `spans` moved by `dt` (a log's offset on the plots' timeline, or back).
pub fn shifted(spans: &[(f64, f64)], dt: f64) -> Vec<(f64, f64)> {
    spans.iter().map(|&(a, b)| (a + dt, b + dt)).collect()
}

/// The parts of `spans` within `t0..=t1`.
pub fn clip(spans: &[(f64, f64)], (t0, t1): (f64, f64)) -> Vec<(f64, f64)> {
    spans.iter().map(|&(a, b)| (a.max(t0), b.min(t1))).filter(|(a, b)| b >= a).collect()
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
    for &(a, b) in spans {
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

/// Whether `t` is in a kept stretch (always, without a filter).
pub fn shows(spans: Option<&[(f64, f64)]>, t: f64) -> bool {
    spans.is_none_or(|s| s.iter().any(|&(a, b)| a <= t && t <= b))
}

/// Whether some time between `a` and `b` is hidden by the filter.
pub fn hides_between(spans: Option<&[(f64, f64)]>, a: f64, b: f64) -> bool {
    let (a, b) = (a.min(b), a.max(b));
    spans.is_some_and(|s| !s.iter().any(|&(s0, s1)| s0 <= a && b <= s1))
}

/// Where playback goes from `t`: `t` itself in kept time, else the start of the next kept
/// stretch (`None` when none is left).
pub fn next_shown(spans: Option<&[(f64, f64)]>, t: f64) -> Option<f64> {
    let Some(s) = spans else { return Some(t) };
    s.iter().find(|&&(_, b)| b >= t).map(|&(a, _)| a.max(t))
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
    fn hidden_time_is_found_and_skipped() {
        assert!(shows(Some(&S), 15.0) && !shows(Some(&S), 25.0) && shows(None, 25.0));
        assert!(!hides_between(Some(&S), 12.0, 18.0));
        assert!(hides_between(Some(&S), 18.0, 32.0));
        assert!(!hides_between(None, 18.0, 32.0));
        assert_eq!(next_shown(Some(&S), 15.0), Some(15.0));
        assert_eq!(next_shown(Some(&S), 25.0), Some(30.0));
        assert_eq!(next_shown(Some(&S), 61.0), None);
        assert_eq!(next_shown(None, 61.0), Some(61.0));
    }
}
