//! Shift+M: the peak or trough nearest the cursor, for the A/B ruler.
//!
//! What counts as a peak follows the zoom: a turn must stand out from the dips on both sides
//! by a share of the series' own range in view (its prominence), so zoomed out only the big
//! climbs and dips count, and zoomed in the small ones do too. Sample rates don't matter: it
//! works on each series' own samples.

/// A turn must stand out by this share of the series' range in view.
pub(crate) const PROMINENCE: f64 = 0.05;

/// The time of the peak or trough nearest `at` among the samples (`t` ascending) in
/// `x0..=x1`, other than one at `at` itself (so pressing again moves on to the next). Samples
/// beyond the view still confirm a turn near its edges. A flat top or bottom gives its middle
/// sample. `keep` says whether a time is shown (the mode filter).
pub(crate) fn nearest(t: &[f64], v: &[f64], (x0, x1): (f64, f64), at: f64, keep: impl Fn(f64) -> bool) -> Option<f64> {
    let n = t.len().min(v.len());
    let (t, v) = (&t[..n], &v[..n]);
    let i0 = t.partition_point(|&x| x < x0);
    let i1 = t.partition_point(|&x| x <= x1);
    let (lo, hi) = v[i0..i1]
        .iter()
        .filter(|x| x.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| (a.min(x), b.max(x)));
    let h = (hi - lo) * PROMINENCE;
    if h.is_nan() || h <= 0.0 {
        return None;
    }
    // A view's width more on each side, to confirm turns near the edges.
    let w = x1 - x0;
    let j0 = t.partition_point(|&x| x < x0 - w);
    let j1 = t.partition_point(|&x| x <= x1 + w);
    let eps = 1e-9 * at.abs().max(1.0);
    turns(&t[j0..j1], &v[j0..j1], h)
        .into_iter()
        .filter(|&x| (x0..=x1).contains(&x) && (x - at).abs() > eps && keep(x))
        .min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()))
}

/// A run of equal samples: its value, and its first and last index.
#[derive(Clone, Copy)]
struct Run {
    v: f64,
    first: usize,
    last: usize,
}

/// The times of every turn that stands out by at least `h` on both sides (a zigzag with
/// hysteresis `h`: a peak is followed by a drop of `h` before anything higher, and preceded
/// by one). NaN samples are passed over.
fn turns(t: &[f64], v: &[f64], h: f64) -> Vec<f64> {
    let mid = |r: Run| t[(r.first + r.last) / 2];
    let mut out = Vec::new();
    // Before the first move of `h`: the lowest and highest so far.
    let (mut low, mut high): (Option<Run>, Option<Run>) = (None, None);
    // Then: rising (a peak is the candidate) or falling (a trough is).
    let mut rising: Option<bool> = None;
    let mut cand = Run { v: 0.0, first: 0, last: 0 };
    let extend = |r: &mut Run, x: f64, i: usize| {
        if x == r.v && i == r.last + 1 {
            r.last = i;
        }
    };
    for (i, &x) in v.iter().enumerate() {
        if !x.is_finite() {
            continue;
        }
        match rising {
            None => {
                let new = Run { v: x, first: i, last: i };
                match &mut low {
                    Some(r) if x < r.v => *r = new,
                    Some(r) => extend(r, x, i),
                    None => low = Some(new),
                }
                match &mut high {
                    Some(r) if x > r.v => *r = new,
                    Some(r) => extend(r, x, i),
                    None => high = Some(new),
                }
                if let (Some(l), Some(hh)) = (low, high) {
                    if hh.v - l.v >= h {
                        // The later of the two is the candidate: the earlier one confirms
                        // its near side (and has no confirmed side of its own).
                        rising = Some(hh.first > l.first);
                        cand = if hh.first > l.first { hh } else { l };
                    }
                }
            }
            Some(up) => {
                let beyond = if up { x > cand.v } else { x < cand.v };
                let back = if up { cand.v - x } else { x - cand.v };
                if beyond {
                    cand = Run { v: x, first: i, last: i };
                } else if x == cand.v {
                    extend(&mut cand, x, i);
                } else if back >= h {
                    out.push(mid(cand));
                    rising = Some(!up);
                    cand = Run { v: x, first: i, last: i };
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(f: impl Fn(f64) -> f64, n: usize, dt: f64) -> (Vec<f64>, Vec<f64>) {
        let t: Vec<f64> = (0..n).map(|i| i as f64 * dt).collect();
        let v = t.iter().map(|&x| f(x)).collect();
        (t, v)
    }

    #[test]
    fn a_sine_turns_at_its_crests_and_troughs() {
        // Period 4 s: crests at 1, 5, 9…; troughs at 3, 7…
        let (t, v) = series(|x| (x * std::f64::consts::FRAC_PI_2).sin(), 1201, 0.01);
        let at = |c: f64| nearest(&t, &v, (0.0, 12.0), c, |_| true).unwrap();
        assert!((at(1.3) - 1.0).abs() < 0.011);
        assert!((at(2.7) - 3.0).abs() < 0.011);
        assert!((at(5.4) - 5.0).abs() < 0.011);
    }

    #[test]
    fn noise_below_the_prominence_is_not_a_turn() {
        // A slow sine (crest at 25 s) with a small fast wiggle: 1% of the range.
        let (t, v) = series(|x| (x * std::f64::consts::PI / 50.0).sin() + 0.01 * (x * 40.0).sin(), 10001, 0.01);
        let p = nearest(&t, &v, (0.0, 100.0), 20.0, |_| true).unwrap();
        assert!((p - 25.0).abs() < 0.5, "the crest, not a wiggle: {p}");
        // Zoomed in on a second, the wiggles are the turns.
        let q = nearest(&t, &v, (20.0, 21.0), 20.5, |_| true).unwrap();
        assert!((q - 20.5).abs() < 0.2, "a wiggle near the cursor: {q}");
    }

    #[test]
    fn the_turn_at_the_cursor_gives_way_to_the_next() {
        let (t, v) = series(|x| (x * std::f64::consts::FRAC_PI_2).sin(), 1201, 0.01);
        let crest = nearest(&t, &v, (0.0, 12.0), 1.2, |_| true).unwrap();
        let next = nearest(&t, &v, (0.0, 12.0), crest, |_| true).unwrap();
        assert!((next - 3.0).abs() < 0.011, "the trough after it: {next}");
    }

    #[test]
    fn a_flat_top_gives_its_middle() {
        let t: Vec<f64> = (0..9).map(f64::from).collect();
        let v = vec![0.0, 1.0, 5.0, 5.0, 5.0, 5.0, 5.0, 1.0, 0.0];
        assert_eq!(nearest(&t, &v, (0.0, 8.0), 0.5, |_| true), Some(4.0));
    }

    #[test]
    fn a_slope_or_a_step_has_no_turn() {
        let t: Vec<f64> = (0..10).map(f64::from).collect();
        let ramp: Vec<f64> = t.clone();
        assert_eq!(nearest(&t, &ramp, (0.0, 9.0), 4.0, |_| true), None);
        let step = vec![0.0, 0.0, 0.0, 0.0, 0.0, 3.0, 3.0, 3.0, 3.0, 3.0];
        assert_eq!(nearest(&t, &step, (0.0, 9.0), 4.0, |_| true), None);
        let flat = vec![2.0; 10];
        assert_eq!(nearest(&t, &flat, (0.0, 9.0), 4.0, |_| true), None);
    }

    #[test]
    fn hidden_times_and_nan_are_passed_over() {
        let (t, mut v) = series(|x| (x * std::f64::consts::FRAC_PI_2).sin(), 1201, 0.01);
        v[200] = f64::NAN;
        // The crest at 1 s is hidden: the trough at 3 s is the nearest shown.
        let p = nearest(&t, &v, (0.0, 12.0), 1.2, |x| !(0.5..1.5).contains(&x)).unwrap();
        assert!((p - 3.0).abs() < 0.011, "{p}");
    }
}
