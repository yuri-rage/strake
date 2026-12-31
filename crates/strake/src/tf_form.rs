//! A transfer function typed as a numerator and a denominator in `s` (`b1*s + b0` over
//! `s^2 + a1*s + a0`): every name but `s` is a value to fit, with a pure time delay beside
//! them. As WebTools SysID's custom form, but the names are read from the formulas.
//!
//! The fit minimizes the weighted gain and phase errors it is given by Levenberg–Marquardt.
//! It starts from linear least squares on `num − H·den` (Sanathanan and Koerner 1963), which
//! needs no guess where the values enter linearly, and from a spread of values otherwise.

use crate::frf::{c_div, c_mul};
use expr::{BinOp, Expr, UnaryOp};
use std::f64::consts::TAU;

/// The most values a form can have.
const MAX_PARAMS: usize = 10;
/// The longest delay fitted (seconds), as for the built-in models.
const MAX_DELAY: f64 = 1.0;
/// Bins used while searching for a start; the last fit uses them all.
const SEARCH_BINS: usize = 150;

type C = (f64, f64);

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Num(f64),
    S,
    Param(usize),
    Neg(Box<Node>),
    Bin(BinOp, Box<Node>, Box<Node>),
    Pow(Box<Node>, i32),
}

impl Node {
    fn eval(&self, s: C, p: &[f64]) -> C {
        match self {
            Node::Num(v) => (*v, 0.0),
            Node::S => s,
            Node::Param(i) => (p[*i], 0.0),
            Node::Neg(a) => {
                let a = a.eval(s, p);
                (-a.0, -a.1)
            }
            Node::Bin(op, a, b) => {
                let (a, b) = (a.eval(s, p), b.eval(s, p));
                match op {
                    BinOp::Add => (a.0 + b.0, a.1 + b.1),
                    BinOp::Sub => (a.0 - b.0, a.1 - b.1),
                    BinOp::Mul => c_mul(a, b),
                    _ => c_div(a, b),
                }
            }
            Node::Pow(a, n) => {
                let a = a.eval(s, p);
                let r = (0..n.unsigned_abs()).fold((1.0, 0.0), |r, _| c_mul(r, a));
                if *n < 0 {
                    c_div((1.0, 0.0), r)
                } else {
                    r
                }
            }
        }
    }
}

/// `H(s) = num / den`, and the names of the values to fit, in the order they are written.
#[derive(Clone, Debug, PartialEq)]
pub struct TfForm {
    num: Node,
    den: Node,
    pub names: Vec<String>,
}

fn whole_number(e: &Expr) -> Option<f64> {
    match e {
        Expr::Num(v) => Some(*v),
        Expr::Unary(UnaryOp::Neg, e) => whole_number(e).map(|v| -v),
        _ => None,
    }
    .filter(|v| v.fract() == 0.0 && v.abs() <= 10.0)
}

fn node(e: &Expr, names: &mut Vec<String>) -> Result<Node, String> {
    let mut param = |n: &str| {
        let i = names.iter().position(|x| x == n).unwrap_or_else(|| {
            names.push(n.to_string());
            names.len() - 1
        });
        Node::Param(i)
    };
    Ok(match e {
        // The parser reads `e` as Euler's number; after a, b, c and d it is a value to fit.
        Expr::Num(v) if *v == std::f64::consts::E => param("e"),
        Expr::Num(v) => Node::Num(*v),
        Expr::Name(n) if n == "s" => Node::S,
        Expr::Name(n) => param(n),
        Expr::Unary(UnaryOp::Neg, a) => Node::Neg(Box::new(node(a, names)?)),
        Expr::Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div), a, b) => {
            Node::Bin(*op, Box::new(node(a, names)?), Box::new(node(b, names)?))
        }
        Expr::Bin(BinOp::Pow, a, b) => {
            let n = whole_number(b).ok_or("a power must be a whole number from -10 to 10")?;
            Node::Pow(Box::new(node(a, names)?), n as i32)
        }
        Expr::Field(m, f) => return Err(format!("{m}.{f} is a log field: use s, numbers and names")),
        Expr::Call(f, _) => return Err(format!("{f}(…) can't be used here (write products with *)")),
        _ => return Err("use only s, numbers, names, + - * / ^ and parentheses".into()),
    })
}

fn parse_part(what: &str, text: &str, names: &mut Vec<String>) -> Result<Node, String> {
    if text.trim().is_empty() {
        return Err(format!("{what}: empty"));
    }
    let e = expr::parse(text).map_err(|e| match e {
        expr::Error::Parse { pos, msg } if msg == "unexpected trailing input" => {
            let rest = text.get(pos..).unwrap_or("");
            format!("{what}: expected an operator before \"{rest}\" (write products with *)")
        }
        e => format!("{what}: {e}"),
    })?;
    node(&e, names).map_err(|e| format!("{what}: {e}"))
}

impl TfForm {
    pub fn parse(num: &str, den: &str) -> Result<Self, String> {
        let mut names = Vec::new();
        let num = parse_part("Numerator", num, &mut names)?;
        let den = parse_part("Denominator", den, &mut names)?;
        if names.is_empty() {
            return Err("Nothing to fit: name at least one value, such as k in k/(s + a).".into());
        }
        if names.len() > MAX_PARAMS {
            return Err(format!("{} values to fit: {MAX_PARAMS} is the most.", names.len()));
        }
        Ok(TfForm { num, den, names })
    }

    /// The response at `freq_hz`: `p` holds the values by `names`, then the delay in seconds.
    pub fn eval(&self, p: &[f64], freq_hz: f64) -> C {
        let w = TAU * freq_hz;
        let wt = w * p[self.names.len()];
        let h = c_div(self.num.eval((0.0, w), p), self.den.eval((0.0, w), p));
        c_mul(h, (wt.cos(), -wt.sin()))
    }

    /// Fit to the measured response `bins`. Err when no start gives a finite response.
    pub fn fit(&self, bins: &[Bin]) -> Result<FormFit, String> {
        let step = bins.len().div_ceil(SEARCH_BINS).max(1);
        let few: Vec<Bin> = bins.iter().step_by(step).copied().collect();
        let mut best: Option<(Vec<f64>, f64)> = None;
        for start in self.starts(&few) {
            let (p, j) = self.descend(&few, start, 100);
            if j.is_finite() && best.as_ref().is_none_or(|(b, bj)| better((&p, j), (b, *bj))) {
                best = Some((p, j));
            }
        }
        let (p, _) = best.ok_or("No values give this form a finite response over these frequencies.")?;
        let (p, sum_sq) = self.descend(bins, p, 200);
        let (unused, tied) = self.unsettled(bins, &p);
        Ok(FormFit { params: p, sum_sq, unused, tied })
    }

    /// The weighted gain (dB) and phase (degrees) errors.
    fn errors(&self, bins: &[Bin], p: &[f64]) -> Vec<f64> {
        let mut out = Vec::with_capacity(2 * bins.len());
        for b in bins {
            let h = self.eval(p, b.freq);
            let db = 20.0 * h.0.hypot(h.1).max(1e-12).log10();
            out.push(b.w_db * (db - b.db));
            out.push(b.w_deg * crate::frf::wrap_deg(h.1.atan2(h.0).to_degrees() - b.deg));
        }
        out
    }

    /// How each error changes with each value: a column per value, then the delay.
    fn slopes(&self, bins: &[Bin], p: &[f64]) -> Vec<Vec<f64>> {
        (0..p.len())
            .map(|k| {
                let d = 1e-5 * p[k].abs().max(1e-4);
                let at = |x: f64| {
                    let mut q = p.to_vec();
                    q[k] = x;
                    self.errors(bins, &q)
                };
                let (hi, lo) = (at(p[k] + d), at(p[k] - d));
                // (across ±180° the wrapped phase jumps by a turn, which is not a slope)
                hi.iter()
                    .zip(&lo)
                    .enumerate()
                    .map(|(i, (h, l))| {
                        let turn = 360.0 * bins[i / 2].w_deg;
                        let mut diff = h - l;
                        if i % 2 == 1 && diff.abs() > turn / 2.0 {
                            diff -= turn * diff.signum();
                        }
                        diff / (2.0 * d)
                    })
                    .collect()
            })
            .collect()
    }

    /// Levenberg–Marquardt from `p`: the values it ends at, and their sum of squared errors.
    fn descend(&self, bins: &[Bin], mut p: Vec<f64>, max_iter: usize) -> (Vec<f64>, f64) {
        let mut r = self.errors(bins, &p);
        let mut cost = sum_sq(&r);
        let mut damping = 1e-2;
        for _ in 0..max_iter {
            if !cost.is_finite() || cost < 1e-14 {
                break;
            }
            let j = self.slopes(bins, &p);
            let n = p.len();
            let grad: Vec<f64> = j.iter().map(|c| -dot(c, &r)).collect();
            let normal: Vec<Vec<f64>> = (0..n).map(|a| (0..n).map(|b| dot(&j[a], &j[b])).collect()).collect();
            let mut stepped = false;
            while damping < 1e12 {
                let mut a = normal.clone();
                for (k, row) in a.iter_mut().enumerate() {
                    row[k] += damping * row[k].max(1e-30);
                }
                if let Some(d) = solve(a, grad.clone()) {
                    let mut q: Vec<f64> = p.iter().zip(&d).map(|(p, d)| p + d).collect();
                    q[n - 1] = q[n - 1].clamp(0.0, MAX_DELAY);
                    let rq = self.errors(bins, &q);
                    let c = sum_sq(&rq);
                    if c < cost {
                        stepped = cost - c > 1e-10 * cost;
                        (p, r, cost) = (q, rq, c);
                        damping = (damping * 0.2).max(1e-12);
                        break;
                    }
                }
                damping *= 4.0;
            }
            if !stepped {
                break;
            }
        }
        (p, cost)
    }

    /// Where to start: the linear solution at several delays, then the best of a spread of
    /// values. The spread is the same every time, so a fit can be repeated.
    fn starts(&self, bins: &[Bin]) -> Vec<Vec<f64>> {
        let mut out: Vec<Vec<f64>> =
            [0.0, 0.005, 0.01, 0.02, 0.04, 0.08, 0.16].iter().filter_map(|&d| self.linear_start(bins, d)).collect();
        let n = self.names.len();
        // Values from 0.01 to ten times the top frequency squared (a 2nd-order constant term).
        let w_max = bins.iter().map(|b| TAU * b.freq).fold(1.0, f64::max);
        let span = (10.0 * w_max * w_max / 0.01).ln();
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut rand = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut spread: Vec<(f64, Vec<f64>)> = (0..3000)
            .map(|_| {
                let mut p: Vec<f64> = (0..n)
                    .map(|_| {
                        let sign = if rand() < 0.2 { -1.0 } else { 1.0 };
                        sign * 0.01 * (rand() * span).exp()
                    })
                    .collect();
                p.push(0.1 * rand());
                (sum_sq(&self.errors(bins, &p)), p)
            })
            .filter(|(c, _)| c.is_finite())
            .collect();
        spread.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.extend(spread.into_iter().take(16).map(|(_, p)| p));
        out
    }

    /// Weighted least squares on `num(p) − H·den(p)`, as if it were linear in the values, each
    /// pass weighted by the last one's denominator. A form that isn't linear still gets a
    /// usable start, or none.
    fn linear_start(&self, bins: &[Bin], delay: f64) -> Option<Vec<f64>> {
        let n = self.names.len();
        let mut p = vec![0.0; n];
        let mut last_den: Vec<f64> = vec![1.0; bins.len()];
        for _ in 0..10 {
            let mut cols = vec![Vec::with_capacity(2 * bins.len()); n];
            let mut rhs = Vec::with_capacity(2 * bins.len());
            for (b, ld) in bins.iter().zip(&last_den) {
                let s = (0.0, TAU * b.freq);
                let (mag, ph) = (10f64.powf(b.db / 20.0), b.deg.to_radians() + s.1 * delay);
                let h = (mag * ph.cos(), mag * ph.sin());
                // Over the gain, so that every bin's error is relative, as in decibels.
                let w = b.w_db / (mag * ld).max(1e-12);
                let g = |p: &[f64]| {
                    let (a, d) = (self.num.eval(s, p), c_mul(h, self.den.eval(s, p)));
                    (w * (a.0 - d.0), w * (a.1 - d.1))
                };
                let zero = g(&vec![0.0; n]);
                rhs.extend([-zero.0, -zero.1]);
                for (k, col) in cols.iter_mut().enumerate() {
                    let mut unit = vec![0.0; n];
                    unit[k] = 1.0;
                    let v = g(&unit);
                    col.extend([v.0 - zero.0, v.1 - zero.1]);
                }
            }
            let size: Vec<f64> = cols.iter().map(|c| dot(c, c).sqrt()).collect();
            let a = (0..n).map(|i| (0..n).map(|j| dot(&cols[i], &cols[j]) / (size[i] * size[j])).collect()).collect();
            let b = (0..n).map(|i| dot(&cols[i], &rhs) / size[i]).collect();
            p = solve(a, b)?.iter().zip(&size).map(|(x, s)| x / s).collect();
            for (b, ld) in bins.iter().zip(&mut last_den) {
                let d = self.den.eval((0.0, TAU * b.freq), &p);
                *ld = d.0.hypot(d.1);
            }
        }
        p.push(delay);
        sum_sq(&self.errors(bins, &p)).is_finite().then_some(p)
    }

    /// The values whose numbers mean nothing alone: those that don't change the response at
    /// all, then those that can change together without changing it (`k` and `b` in
    /// `k*b/(s + a)`), which are looked for only when every value has an effect.
    fn unsettled(&self, bins: &[Bin], p: &[f64]) -> (Vec<String>, Vec<String>) {
        let n = self.names.len();
        let mut cols = self.slopes(bins, p);
        cols.truncate(n);
        let size: Vec<f64> = cols.iter().map(|c| dot(c, c).sqrt()).collect();
        let unused: Vec<String> = self
            .names
            .iter()
            .zip(&size)
            .zip(p)
            .filter(|((_, z), v)| *z * v.abs().max(1e-4) < 1e-6)
            .map(|((n, _), _)| n.clone())
            .collect();
        if !unused.is_empty() {
            return (unused, Vec::new());
        }
        // The direction that changes the response least, by inverse iteration.
        let a: Vec<Vec<f64>> =
            (0..n).map(|i| (0..n).map(|j| dot(&cols[i], &cols[j]) / (size[i] * size[j])).collect()).collect();
        let mut v: Vec<f64> = (0..n).map(|i| 1.0 + 0.1 * i as f64).collect();
        for _ in 0..20 {
            let mut m = a.clone();
            for (k, row) in m.iter_mut().enumerate() {
                row[k] += 1e-13;
            }
            let Some(x) = solve(m, v.clone()) else { break };
            let len = dot(&x, &x).sqrt();
            v = x.iter().map(|x| x / len).collect();
        }
        let change = (0..n).map(|i| v[i] * dot(&a[i], &v)).sum::<f64>();
        if change > 1e-9 {
            return Default::default();
        }
        let tied = self.names.iter().zip(&v).filter(|(_, v)| v.abs() > 0.02).map(|(n, _)| n.clone()).collect();
        (Vec::new(), tied)
    }
}

/// One frequency of a measured response, and the weights of its gain and phase errors.
#[derive(Clone, Copy, Debug)]
pub struct Bin {
    pub freq: f64,
    pub db: f64,
    pub deg: f64,
    pub w_db: f64,
    pub w_deg: f64,
}

#[derive(Clone, Debug)]
pub struct FormFit {
    /// By the form's `names`, then the delay in seconds.
    pub params: Vec<f64>,
    /// The sum of the squared weighted errors.
    pub sum_sq: f64,
    /// Values without any effect on the response.
    pub unused: Vec<String>,
    /// Values that can change together without changing the response.
    pub tied: Vec<String>,
}

/// Whether fit `a` is better than `b`: closer, or as close with fewer negative values
/// (`wn` and `zeta` can both change sign and give the same response).
fn better(a: (&[f64], f64), b: (&[f64], f64)) -> bool {
    let near = 1e-6 * a.1.max(b.1) + 1e-9;
    if (a.1 - b.1).abs() <= near {
        let negative = |p: &[f64]| p.iter().filter(|v| **v < 0.0).count();
        return negative(a.0) < negative(b.0);
    }
    a.1 < b.1
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn sum_sq(v: &[f64]) -> f64 {
    dot(v, v)
}

/// Solve `a·x = b` by elimination with row pivoting. None when it has no finite solution.
fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    for c in 0..n {
        let best = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        a.swap(c, best);
        b.swap(c, best);
        if a[c][c] == 0.0 {
            return None;
        }
        for r in c + 1..n {
            let f = a[r][c] / a[c][c];
            let (top, below) = a.split_at_mut(r);
            for (x, y) in below[0][c..].iter_mut().zip(&top[c][c..]) {
                *x -= f * y;
            }
            b[r] -= f * b[c];
        }
    }
    for c in (0..n).rev() {
        b[c] = (b[c] - dot(&a[c][c + 1..], &b[c + 1..])) / a[c][c];
    }
    b.iter().all(|x| x.is_finite()).then_some(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bins_of(form: &TfForm, p: &[f64]) -> Vec<Bin> {
        (1..=80)
            .map(|i| {
                let freq = i as f64 * 0.25;
                let h = form.eval(p, freq);
                let (db, deg) = (20.0 * h.0.hypot(h.1).log10(), h.1.atan2(h.0).to_degrees());
                Bin { freq, db, deg, w_db: 1.0, w_deg: 0.132 }
            })
            .collect()
    }

    /// Forms linear in their values and not, with zeros, integrators, negative gains, an
    /// unstable pole and delays, all come back from their own response.
    #[test]
    fn forms_are_fitted_to_their_own_response() {
        for (num, den, want) in [
            ("k", "s + a", vec![10.0, 5.0, 0.01]),
            ("-k", "s*(s + a)", vec![400.0, 8.0, 0.02]),
            ("b1*s + b0", "s^2 + a1*s + a0", vec![30.0, 90.0, 12.0, 400.0, 0.015]),
            ("k*(s + z)", "s^2 - m", vec![-25.0, 1.5, 9.0, 0.03]),
            ("k*wn^2", "s**2 + 2*zeta*wn*s + wn**2", vec![2.0, 40.0, 0.3, 0.02]),
            ("k*(tz*s + 1)", "(tp*s + 1)*(s^2 + 2*z*w*s + w^2)", vec![900.0, 0.2, 0.05, 0.4, 30.0, 0.01]),
            ("a*s + b", "s^3 + c*s^2 + d*s + e", vec![500.0, 900.0, 25.0, 700.0, 2500.0, 0.0]),
        ] {
            let form = TfForm::parse(num, den).unwrap();
            let fit = form.fit(&bins_of(&form, &want)).unwrap();
            assert!(fit.tied.is_empty() && fit.unused.is_empty(), "{num} / {den}: {:?} {:?}", fit.tied, fit.unused);
            for (i, (got, want)) in fit.params.iter().zip(&want).enumerate() {
                assert!(
                    (got - want).abs() < 1e-3 * want.abs() + 1e-5,
                    "{num} / {den}: value {i} is {got}, want {want} (all: {:?}, error {})",
                    fit.params,
                    fit.sum_sq
                );
            }
        }
    }

    #[test]
    fn values_that_only_act_together_are_named() {
        let form = TfForm::parse("k*b", "s + a").unwrap();
        let fit = form.fit(&bins_of(&form, &[2.0, 5.0, 4.0, 0.0])).unwrap();
        assert_eq!(fit.tied, ["k", "b"]);
        assert!((fit.params[0] * fit.params[1] - 10.0).abs() < 1e-3, "{:?}", fit.params);
        // Every coefficient scaled alike gives the same response.
        let form = TfForm::parse("b0", "a1*s + a0").unwrap();
        let fit = form.fit(&bins_of(&form, &[2.0, 1.0, 4.0, 0.0])).unwrap();
        assert_eq!(fit.tied, ["b0", "a1", "a0"]);
        // Values that cancel aren't tied to each other.
        let form = TfForm::parse("k*c/c + 0*d", "s + a").unwrap();
        let fit = form.fit(&bins_of(&form, &[2.0, 3.0, 1.0, 4.0, 0.0])).unwrap();
        assert_eq!((fit.unused, fit.tied), (vec!["c".to_string(), "d".into()], vec![]));
    }

    #[test]
    fn names_are_read_in_order_and_mistakes_explained() {
        assert_eq!(TfForm::parse("d*s + e", "s^2 + a*s + d").unwrap().names, ["d", "e", "a"]);
        for (num, den, says) in [
            ("", "s + a", "Numerator: empty"),
            ("k", "2s + a", "write products with *"),
            ("k", "s(s + a)", "write products with *"),
            ("k", "s^a", "whole number"),
            ("k", "s^0.5", "whole number"),
            ("RATE.R", "s", "log field"),
            ("1", "s + 2", "Nothing to fit"),
            ("pi", "s + 2", "Nothing to fit"),
            ("k", "(s + a", "Denominator: "),
            ("k > 1", "s", "use only"),
        ] {
            let e = TfForm::parse(num, den).unwrap_err();
            assert!(e.contains(says), "{num} / {den}: {e}");
        }
    }
}
