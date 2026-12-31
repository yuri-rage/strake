//! Airspeed Fit pane: offline batch calibration of `ARSPD*_RATIO` using the horizontal
//! wind triangle (`|Vg - W| = sqrt(ratio) * sqrt(DiffPress) * EAS2TAS`), matching
//! ArduPilot WebTools `AirspeedFit/airspeedfit_core.js`.
//!
//! Pure offline math (no network weather lookup): temperature comes from ISA at field
//! elevation, `BARO.GndTemp` at takeoff, or a user-entered value.

use crate::plot_zoom::{decimals, hover_values};
use crate::state::{AppState, LogKey};
use crate::time_link::TimeLink;
use crate::util::{cluster, series_color, PALETTE};
use egui::{Color32, RichText};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotPoints};
use logcore::Log;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

// Physical constants, matched to ArduPilot (`AP_Baro` / `AP_Math`) and WebTools AirspeedFit.
const SSL_AIR_DENSITY: f64 = 1.225; // kg/m^3
const ISA_GAS_CONSTANT: f64 = 287.05; // J/(kg·K)
const ISA_LAPSE_RATE: f64 = 0.0065; // K/m
const C_TO_KELVIN: f64 = 273.15;
const ISA_SSL_TEMP_K: f64 = 288.15; // 15 °C
const STANDARD_GRAVITY: f64 = 9.80665; // m/s^2
pub const DEFAULT_Q_WIND: f64 = 0.02; // m/s / sqrt(s)

/// ISA air temperature (°C) at geometric altitude `alt_m` (m AMSL).
pub fn isa_temperature_at_alt_c(alt_m: f64) -> f64 {
    (ISA_SSL_TEMP_K - C_TO_KELVIN) - ISA_LAPSE_RATE * alt_m
}

/// Outside air temperature at `rel_alt_m` above ground from a ground temperature.
pub fn air_temperature_c(ground_temp_c: f64, rel_alt_m: f64) -> f64 {
    ground_temp_c - ISA_LAPSE_RATE * rel_alt_m
}

/// Equivalent-to-true airspeed factor `sqrt(rho_ssl / rho)`, mirroring `AP_Baro::get_EAS2TAS_simple`.
pub fn eas2tas(static_pressure_pa: f64, temp_c: f64) -> f64 {
    let temp_k = temp_c + C_TO_KELVIN;
    // (also a NaN or infinite input: no density from it)
    if !(temp_k > 0.0 && temp_k.is_finite() && static_pressure_pa > 0.0 && static_pressure_pa.is_finite()) {
        return 1.0;
    }
    let rho = static_pressure_pa / (ISA_GAS_CONSTANT * temp_k);
    (SSL_AIR_DENSITY / rho).sqrt()
}

/// Density altitude (m) implied by an EAS2TAS factor.
pub fn density_altitude_m(e2t: f64) -> f64 {
    if !e2t.is_finite() || e2t <= 0.0 {
        return 0.0;
    }
    let n = STANDARD_GRAVITY / (ISA_GAS_CONSTANT * ISA_LAPSE_RATE) - 1.0;
    let rho_ratio = 1.0 / (e2t * e2t);
    (ISA_SSL_TEMP_K / ISA_LAPSE_RATE) * (1.0 - rho_ratio.powf(1.0 / n))
}

/// Circular standard deviation (deg) of horizontal ground-course direction.
pub fn course_spread_deg(vn: &[f64], ve: &[f64]) -> f64 {
    let (mut sc, mut ss, mut n) = (0.0, 0.0, 0usize);
    for (&n_, &e_) in vn.iter().zip(ve) {
        let spd = n_.hypot(e_);
        if spd > 1.0 {
            sc += n_ / spd;
            ss += e_ / spd;
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    let r = (sc / n as f64).hypot(ss / n as f64).clamp(1e-12, 1.0);
    (-2.0 * r.ln()).sqrt().to_degrees()
}

/// Heuristic window from differential pressure: first to last sample in `[lo, hi]` above
/// a quarter of the mean differential pressure (half the mean airspeed).
pub fn auto_window(t: &[f64], dpress: &[f64], lo: f64, hi: f64) -> Option<(f64, f64)> {
    let (mut sum, mut n) = (0.0, 0usize);
    for (&ti, &dp) in t.iter().zip(dpress) {
        if ti >= lo && ti <= hi && dp.is_finite() {
            sum += dp.max(0.0);
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    let threshold = 0.25 * (sum / n as f64);
    let (mut t0, mut t1) = (None, None);
    for (&ti, &dp) in t.iter().zip(dpress) {
        if ti >= lo && ti <= hi && dp.is_finite() && dp > threshold {
            if t0.is_none() {
                t0 = Some(ti);
            }
            t1 = Some(ti);
        }
    }
    Some((t0?, t1?))
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut pivot = col;
        for row in (col + 1)..3 {
            if a[row][col].abs() > a[pivot][col].abs() {
                pivot = row;
            }
        }
        if a[pivot][col].abs() < 1e-15 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        let div = a[col][col];
        for row in (col + 1)..3 {
            let f = a[row][col] / div;
            for c in col..3 {
                a[row][c] -= f * a[col][c];
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = [0.0; 3];
    for row in (0..3).rev() {
        let mut s = b[row];
        for c in (row + 1)..3 {
            s -= a[row][c] * x[c];
        }
        x[row] = s / a[row][row];
    }
    Some(x)
}

fn invert_3x3(a: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let mut inv = [[0.0; 3]; 3];
    for col in 0..3 {
        let mut e = [0.0; 3];
        e[col] = 1.0;
        let x = solve_3x3(a, e)?;
        for row in 0..3 {
            inv[row][col] = x[row];
        }
    }
    Some(inv)
}

/// Constant-wind fit result for one sensor.
#[derive(Clone, Debug)]
pub struct ConstWindFit {
    #[cfg(test)]
    pub ratio: f64,
    pub k: f64,
    /// The ratio's standard error with the wind fitted alongside it.
    pub ratio_stderr: f64,
    pub wind_ne: [f64; 2],
    pub residual_rms: f64,
    pub course_spread_deg: f64,
    pub notes: Vec<String>,
}

fn refine(
    vn: &[f64],
    ve: &[f64],
    vd: &[f64],
    u: &[f64],
    wn0: f64,
    we0: f64,
    k0: f64,
) -> (f64, f64, f64, f64, [[f64; 3]; 3]) {
    let n = u.len();
    let rss_at = |p: &[f64; 3]| -> f64 {
        (0..n)
            .map(|i| {
                let (dn, de) = (vn[i] - p[0], ve[i] - p[1]);
                let ri = (dn * dn + de * de + vd[i] * vd[i]).sqrt() - p[2] * u[i];
                ri * ri
            })
            .sum()
    };
    let mut p = [wn0, we0, k0];
    let mut rss_p = rss_at(&p);
    for _ in 0..30 {
        let mut jtj = [[0.0; 3]; 3];
        let mut jtr = [0.0; 3];
        for i in 0..n {
            let dn = vn[i] - p[0];
            let de = ve[i] - p[1];
            let d = (dn * dn + de * de + vd[i] * vd[i]).sqrt().max(1e-6);
            let ri = d - p[2] * u[i];
            let j = [-dn / d, -de / d, -u[i]];
            for a in 0..3 {
                jtr[a] += j[a] * ri;
                for b in 0..3 {
                    jtj[a][b] += j[a] * j[b];
                }
            }
        }
        let Some(step) = solve_3x3(jtj, jtr) else { break };
        // Halve the step until the fit improves, so a poorly conditioned (near-straight)
        // flight can't send it off to infinity.
        let mut h = 1.0;
        let mut moved = None;
        for _ in 0..20 {
            let q = [p[0] - h * step[0], p[1] - h * step[1], p[2] - h * step[2]];
            let r = rss_at(&q);
            if r.is_finite() && r <= rss_p {
                moved = Some((q, r));
                break;
            }
            h *= 0.5;
        }
        let Some((q, r)) = moved else { break };
        p = q;
        rss_p = r;
        if h * (step[0] * step[0] + step[1] * step[1] + step[2] * step[2]).sqrt() < 1e-8 {
            break;
        }
    }
    let mut rss = 0.0;
    let mut jtj = [[0.0; 3]; 3];
    for i in 0..n {
        let dn = vn[i] - p[0];
        let de = ve[i] - p[1];
        let d = (dn * dn + de * de + vd[i] * vd[i]).sqrt().max(1e-6);
        let ri = d - p[2] * u[i];
        rss += ri * ri;
        let j = [-dn / d, -de / d, -u[i]];
        for a in 0..3 {
            for b in 0..3 {
                jtj[a][b] += j[a] * j[b];
            }
        }
    }
    let dof = n.saturating_sub(3).max(1) as f64;
    let sigma2 = rss / dof;
    let cov = invert_3x3(jtj).map(|inv| inv.map(|row| row.map(|v| v * sigma2))).unwrap_or([[f64::NAN; 3]; 3]);
    (p[0], p[1], p[2], (rss / n as f64).sqrt(), cov)
}

/// Constant-wind Gauss-Newton fit for `[Wn, We, k = sqrt(ratio)]`.
pub fn calibrate(vn: &[f64], ve: &[f64], vd: &[f64], u: &[f64]) -> Result<ConstWindFit, String> {
    let n = u.len();
    if n < 4 {
        return Err(format!("Need at least 4 samples to solve (got {n})."));
    }
    let (mut k0_sum, mut k0_n) = (0.0, 0usize);
    for i in 0..n {
        if u[i] > 1e-6 {
            k0_sum += (vn[i] * vn[i] + ve[i] * ve[i] + vd[i] * vd[i]).sqrt() / u[i];
            k0_n += 1;
        }
    }
    if k0_n == 0 {
        return Err("Airspeed differential pressure is zero across the window.".into());
    }
    let (wn, we, k, rms, cov) = refine(vn, ve, vd, u, 0.0, 0.0, k0_sum / k0_n as f64);
    let ratio = k * k;
    let var_k = cov[2][2];
    let ratio_stderr = if var_k.is_finite() && var_k >= 0.0 { 2.0 * k.abs() * var_k.sqrt() } else { f64::NAN };
    let spread = course_spread_deg(vn, ve);
    let mut notes = Vec::new();
    if k <= 0.0 {
        notes.push(format!("Fit gave a non-positive scale (ratio {ratio:.3}); data may be under-constrained."));
    }
    if spread <= 10.0 {
        notes.push(format!("Low ground-course spread ({spread:.0}°); more turning helps separate wind from ratio."));
    }
    let stderr_frac = if ratio_stderr.is_finite() && ratio > 0.0 { ratio_stderr / ratio } else { f64::INFINITY };
    if stderr_frac >= 0.1 {
        notes.push(format!(
            "Ratio uncertainty (constant-wind fit) is ±{:.0}%; wind and ratio are weakly separated.",
            (stderr_frac * 100.0).min(999.0)
        ));
    }
    Ok(ConstWindFit {
        #[cfg(test)]
        ratio,
        k,
        ratio_stderr,
        wind_ne: [wn, we],
        residual_rms: rms,
        course_spread_deg: spread,
        notes,
    })
}

/// 2-state `[Wn, We]` iterated EKF forward pass + RTS backward smoother with scale `k` fixed.
#[allow(clippy::too_many_arguments)]
fn wind_smoother(
    time: &[f64],
    vn: &[f64],
    ve: &[f64],
    vd: &[f64],
    u: &[f64],
    k: f64,
    q_wind: f64,
    r_meas: f64,
    x0: [f64; 2],
    p0: [[f64; 2]; 2],
    iters: usize,
) -> (Vec<[f64; 2]>, Vec<[[f64; 2]; 2]>) {
    let n = u.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }
    let r = r_meas * r_meas;
    // Process noise grows with the time between samples, so a gap (disarmed, filtered out)
    // lets the wind change as much as that time allows.
    let qd = |i: usize| q_wind * q_wind * (time[i] - time[i - 1]).max(0.0);
    let mut xbar = vec![x0; n];
    let mut xs = vec![x0; n];
    let mut ps = vec![p0; n];

    for _ in 0..iters {
        let mut m_f = vec![[0.0; 2]; n];
        let mut p_f = vec![[[0.0; 2]; 2]; n];
        let mut m_p = vec![[0.0; 2]; n];
        let mut p_p = vec![[[0.0; 2]; 2]; n];
        for t in 0..n {
            let (mp, pp) = if t == 0 {
                (x0, p0)
            } else {
                let qd = qd(t);
                (m_f[t - 1], [[p_f[t - 1][0][0] + qd, p_f[t - 1][0][1]], [p_f[t - 1][1][0], p_f[t - 1][1][1] + qd]])
            };
            m_p[t] = mp;
            p_p[t] = pp;

            let wb = xbar[t][0];
            let eb = xbar[t][1];
            let dn = vn[t] - wb;
            let de = ve[t] - eb;
            let db = (dn * dn + de * de + vd[t] * vd[t]).sqrt().max(1e-6);
            let h = [-dn / db, -de / db];
            let hb = db - k * u[t];
            let dm = [mp[0] - wb, mp[1] - eb];
            let innov = -(hb + h[0] * dm[0] + h[1] * dm[1]);
            let pph = [pp[0][0] * h[0] + pp[0][1] * h[1], pp[1][0] * h[0] + pp[1][1] * h[1]];
            let s = (h[0] * pph[0] + h[1] * pph[1] + r).max(1e-18);
            let kg = [pph[0] / s, pph[1] / s];
            m_f[t] = [mp[0] + kg[0] * innov, mp[1] + kg[1] * innov];

            // Joseph form: A = I - K H, P_f = A P_p A^T + K K^T R
            let a = [[1.0 - kg[0] * h[0], -kg[0] * h[1]], [-kg[1] * h[0], 1.0 - kg[1] * h[1]]];
            let ap = [
                [a[0][0] * pp[0][0] + a[0][1] * pp[1][0], a[0][0] * pp[0][1] + a[0][1] * pp[1][1]],
                [a[1][0] * pp[0][0] + a[1][1] * pp[1][0], a[1][0] * pp[0][1] + a[1][1] * pp[1][1]],
            ];
            let mut pft = [
                [ap[0][0] * a[0][0] + ap[0][1] * a[0][1], ap[0][0] * a[1][0] + ap[0][1] * a[1][1]],
                [ap[1][0] * a[0][0] + ap[1][1] * a[0][1], ap[1][0] * a[1][0] + ap[1][1] * a[1][1]],
            ];
            pft[0][0] += kg[0] * kg[0] * r;
            pft[0][1] += kg[0] * kg[1] * r;
            pft[1][0] += kg[1] * kg[0] * r;
            pft[1][1] += kg[1] * kg[1] * r;
            p_f[t] = pft;
        }

        // RTS backward smoother (F = I).
        xs[n - 1] = m_f[n - 1];
        ps[n - 1] = p_f[n - 1];
        for t in (0..n.saturating_sub(1)).rev() {
            let pn = p_p[t + 1];
            let det = pn[0][0] * pn[1][1] - pn[0][1] * pn[1][0];
            if det.abs() < 1e-300 {
                xs[t] = m_f[t];
                ps[t] = p_f[t];
                continue;
            }
            let inv = [[pn[1][1] / det, -pn[0][1] / det], [-pn[1][0] / det, pn[0][0] / det]];
            let c = [
                [
                    p_f[t][0][0] * inv[0][0] + p_f[t][0][1] * inv[1][0],
                    p_f[t][0][0] * inv[0][1] + p_f[t][0][1] * inv[1][1],
                ],
                [
                    p_f[t][1][0] * inv[0][0] + p_f[t][1][1] * inv[1][0],
                    p_f[t][1][0] * inv[0][1] + p_f[t][1][1] * inv[1][1],
                ],
            ];
            let dx = [xs[t + 1][0] - m_p[t + 1][0], xs[t + 1][1] - m_p[t + 1][1]];
            xs[t] = [m_f[t][0] + c[0][0] * dx[0] + c[0][1] * dx[1], m_f[t][1] + c[1][0] * dx[0] + c[1][1] * dx[1]];
            let dp = [
                [ps[t + 1][0][0] - pn[0][0], ps[t + 1][0][1] - pn[0][1]],
                [ps[t + 1][1][0] - pn[1][0], ps[t + 1][1][1] - pn[1][1]],
            ];
            let cdp = [
                [c[0][0] * dp[0][0] + c[0][1] * dp[1][0], c[0][0] * dp[0][1] + c[0][1] * dp[1][1]],
                [c[1][0] * dp[0][0] + c[1][1] * dp[1][0], c[1][0] * dp[0][1] + c[1][1] * dp[1][1]],
            ];
            let mut pst = [
                [cdp[0][0] * c[0][0] + cdp[0][1] * c[0][1], cdp[0][0] * c[1][0] + cdp[0][1] * c[1][1]],
                [cdp[1][0] * c[0][0] + cdp[1][1] * c[0][1], cdp[1][0] * c[1][0] + cdp[1][1] * c[1][1]],
            ];
            pst[0][0] += p_f[t][0][0];
            pst[0][1] += p_f[t][0][1];
            pst[1][0] += p_f[t][1][0];
            pst[1][1] += p_f[t][1][1];
            ps[t] = pst;
        }
        xbar.copy_from_slice(&xs);
    }
    (xs, ps)
}

#[derive(Clone, Debug)]
pub struct SensorResult {
    pub param_name: String,
    pub logged_ratio: f64,
    pub ratio: f64,
    pub ratio_stderr: f64,
    pub residual_rms: f64,
    pub course_spread_deg: f64,
    pub notes: Vec<String>,
    pub pred: Vec<f64>,
    pub logged_tas: Vec<f64>,
    pub resid: Vec<f64>,
}

#[derive(Clone, Debug)]
pub struct FitResult {
    pub t: Vec<f64>,
    pub wind_ne: Vec<[f64; 2]>,
    pub wind_mean: [f64; 2],
    pub wind_drift: f64,
    /// The EKF's own wind estimate (`XKF2`/`NKF2` `VWN`, `VWE` of the same core) on `t`.
    pub ekf_wind: Option<Vec<[f64; 2]>>,
    pub d_truth: Vec<f64>,
    pub field_alt_m: f64,
    pub ground_temp_c: f64,
    pub mean_eas2tas: f64,
    pub density_alt_m: f64,
    pub vel_source: String,
    pub window: (f64, f64),
    pub n_samples: usize,
    pub sensors: Vec<SensorResult>,
    /// Sensors left out: no differential pressure for most of the time (parameter names).
    pub skipped: Vec<String>,
}

/// Per-sensor output from [`calibrate_combined`].
#[derive(Clone, Debug)]
pub struct CombinedSensor {
    /// The sensor's airspeed at ratio 1 on the decimated grid.
    pub u: Vec<f64>,
    pub ratio: f64,
    pub ratio_stderr: f64,
    pub residual_rms: f64,
    pub pred: Vec<f64>,
    pub resid: Vec<f64>,
}

/// Combined time-varying-wind smoother output.
pub struct CombinedFit {
    pub t: Vec<f64>,
    pub wind_ne: Vec<[f64; 2]>,
    pub wind_drift: f64,
    pub d_truth: Vec<f64>,
    pub sensors: Vec<CombinedSensor>,
}

/// Combined time-varying-wind smoother alternating wind and per-sensor ratio.
#[allow(clippy::too_many_arguments)]
pub fn calibrate_combined(
    t: &[f64],
    vn: &[f64],
    ve: &[f64],
    vd: &[f64],
    u_list: &[Vec<f64>],
    seeds: &[ConstWindFit],
    q_wind: f64,
) -> CombinedFit {
    let s_count = u_list.len();
    let n0 = t.len();
    let mut dt_full = 1.0;
    if n0 > 1 {
        let mut diffs: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).filter(|d| d.is_finite() && *d > 0.0).collect();
        if !diffs.is_empty() {
            diffs.sort_by(f64::total_cmp);
            dt_full = diffs[diffs.len() / 2];
        }
    }
    // The wind changes slowly: 2 Hz is enough (WebTools `target_rate_hz`).
    let stride = (0.5 / dt_full).round().max(1.0) as usize;
    let stride = stride.max(n0.div_ceil(8000)).max(1);

    let mut td = Vec::new();
    let mut vnd = Vec::new();
    let mut ved = Vec::new();
    let mut vdd = Vec::new();
    let mut us = vec![Vec::new(); s_count];
    for i in (0..n0).step_by(stride) {
        td.push(t[i]);
        vnd.push(vn[i]);
        ved.push(ve[i]);
        vdd.push(vd[i]);
        for s in 0..s_count {
            us[s].push(u_list[s][i]);
        }
    }
    let n = td.len();
    let r_sum: f64 = seeds.iter().map(|sd| if sd.residual_rms.is_finite() { sd.residual_rms } else { 1.0 }).sum();
    // The seeds' mean wind, over those that came out finite (else calm).
    let finite: Vec<[f64; 2]> =
        seeds.iter().map(|sd| sd.wind_ne).filter(|w| w[0].is_finite() && w[1].is_finite()).collect();
    let mean =
        |k: usize| if finite.is_empty() { 0.0 } else { finite.iter().map(|w| w[k]).sum::<f64>() / finite.len() as f64 };
    let (wn0, we0) = (mean(0), mean(1));
    let r_meas = (r_sum / s_count as f64).max(0.3);
    let x0 = [wn0, we0];
    let p0 = [[25.0, 0.0], [0.0, 25.0]];

    let mut k: Vec<f64> = seeds.iter().map(|sd| if sd.k.is_finite() && sd.k > 0.0 { sd.k } else { 1.3 }).collect();
    let mut xs = vec![x0; n];
    let mut avg_tas = vec![0.0; n];
    for _ in 0..6 {
        for i in 0..n {
            let mut sum = 0.0;
            for s in 0..s_count {
                sum += k[s] * us[s][i];
            }
            avg_tas[i] = sum / s_count as f64;
        }
        let (x_out, _) = wind_smoother(&td, &vnd, &ved, &vdd, &avg_tas, 1.0, q_wind, r_meas, x0, p0, 5);
        xs = x_out;
        let mut max_delta = 0.0_f64;
        for s in 0..s_count {
            let (mut num, mut den) = (0.0, 0.0);
            for i in 0..n {
                let dn = vnd[i] - xs[i][0];
                let de = ved[i] - xs[i][1];
                let d = (dn * dn + de * de + vdd[i] * vdd[i]).sqrt();
                num += d * us[s][i];
                den += us[s][i] * us[s][i];
            }
            if den > 1e-12 {
                let k_new = num / den;
                max_delta = max_delta.max((k_new - k[s]).abs());
                k[s] = k_new;
            }
        }
        if max_delta < 1e-4 {
            break;
        }
    }

    let mwn = xs.iter().map(|w| w[0]).sum::<f64>() / n.max(1) as f64;
    let mwe = xs.iter().map(|w| w[1]).sum::<f64>() / n.max(1) as f64;
    let wind_drift = xs.iter().map(|w| (w[0] - mwn).hypot(w[1] - mwe)).fold(0.0_f64, f64::max);
    let d_truth: Vec<f64> =
        (0..n).map(|i| ((vnd[i] - xs[i][0]).powi(2) + (ved[i] - xs[i][1]).powi(2) + vdd[i].powi(2)).sqrt()).collect();

    let mut per_sensor = Vec::with_capacity(s_count);
    for s in 0..s_count {
        let mut rss = 0.0;
        let mut den = 0.0;
        let mut pred = Vec::with_capacity(n);
        let mut resid = Vec::with_capacity(n);
        for i in 0..n {
            let p = k[s] * us[s][i];
            let r = d_truth[i] - p;
            pred.push(p);
            resid.push(r);
            rss += r * r;
            den += us[s][i] * us[s][i];
        }
        let dof = n.saturating_sub(1).max(1) as f64;
        let var_k = if den > 1e-12 { (rss / dof) / den } else { f64::NAN };
        let ratio = k[s] * k[s];
        let stderr = if var_k.is_finite() && var_k >= 0.0 { 2.0 * k[s].abs() * var_k.sqrt() } else { f64::NAN };
        let rms = (rss / n.max(1) as f64).sqrt();
        per_sensor.push(CombinedSensor {
            u: us[s].clone(),
            ratio,
            ratio_stderr: stderr,
            residual_rms: rms,
            pred,
            resid,
        });
    }
    CombinedFit { t: td, wind_ne: xs, wind_drift, d_truth, sensors: per_sensor }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum TempSource {
    #[default]
    Isa,
    BaroGndTemp,
    Custom,
}

impl TempSource {
    fn label(self) -> &'static str {
        match self {
            TempSource::Isa => "ISA",
            TempSource::BaroGndTemp => "BARO.GndTemp",
            TempSource::Custom => "Custom",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum PlotTab {
    #[default]
    Airspeed,
    Residual,
    Wind,
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub armed_only: bool,
    pub plot_range_only: bool,
    pub plot_tab: PlotTab,
    pub q_wind: f64,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { armed_only: true, plot_range_only: false, plot_tab: PlotTab::Airspeed, q_wind: DEFAULT_Q_WIND }
    }
}

type CacheKey = (LogKey, bool, Option<(u64, u64)>, crate::time_filter::FilterKey, u8, u64, u64);

pub struct AirspeedFitState {
    armed_only: bool,
    plot_range_only: bool,
    temp_source: TempSource,
    custom_temp_c: f64,
    q_wind: f64,
    plot_tab: PlotTab,
    /// Show all of the plot next frame.
    fit: bool,
    shown: Option<(CacheKey, Result<FitResult, String>)>,
    job: Option<(CacheKey, Receiver<Result<FitResult, String>>)>,
    settle: crate::util::Settle<CacheKey>,
    /// The log's BARO.GndTemp and first POS.Alt, read once per log rather than every frame.
    field: Option<(LogKey, Option<f64>, f64)>,
}

impl Default for AirspeedFitState {
    fn default() -> Self {
        Self {
            armed_only: true,
            plot_range_only: false,
            temp_source: TempSource::Isa,
            custom_temp_c: 15.0,
            q_wind: DEFAULT_Q_WIND,
            plot_tab: PlotTab::Airspeed,
            fit: false,
            shown: None,
            job: None,
            settle: Default::default(),
            field: None,
        }
    }
}

impl AirspeedFitState {
    /// Each airspeed sensor's airspeed, the GPS ground speed, and the barometric altitude on
    /// the right axis.
    pub fn plot_sources(&self, log: &Log) -> Option<crate::tool_sources::Sources> {
        use crate::tool_sources::{field, Sources};
        let mut arsp: Vec<_> = log.messages.values().filter(|t| t.base == "ARSP" && t.has_num("Airspeed")).collect();
        arsp.sort_by_key(|t| t.instance.unwrap_or(-1));
        let mut fields: Vec<String> = arsp.iter().map(|t| format!("{}.Airspeed", t.name)).collect();
        if fields.is_empty() {
            return None;
        }
        fields.extend(field(log, "GPS", "Spd"));
        fields.extend(field(log, "BARO", "Alt").map(|f| format!("{f}:2")));
        Sources::new("Airspeed Fit", fields)
    }

    pub fn prefs(&self) -> Prefs {
        Prefs {
            armed_only: self.armed_only,
            plot_range_only: self.plot_range_only,
            plot_tab: self.plot_tab,
            q_wind: self.q_wind,
        }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        self.armed_only = p.armed_only;
        self.plot_range_only = p.plot_range_only;
        self.plot_tab = p.plot_tab;
        if p.q_wind.is_finite() && p.q_wind > 0.0 {
            self.q_wind = p.q_wind.clamp(0.001, 0.5);
        }
    }
}

fn interp(ts: &[f64], ys: &[f64], t: f64) -> f64 {
    if ts.is_empty() || ys.is_empty() || t < ts[0] || t > ts[ts.len() - 1] {
        return f64::NAN;
    }
    let idx = ts.partition_point(|&x| x < t);
    if idx == 0 {
        return ys[0];
    }
    if idx >= ts.len() {
        return ys[ts.len() - 1];
    }
    let (t0, t1) = (ts[idx - 1], ts[idx]);
    let dt = t1 - t0;
    if dt <= 0.0 {
        return ys[idx];
    }
    let f = (t - t0) / dt;
    ys[idx - 1] + f * (ys[idx] - ys[idx - 1])
}

/// The first plausible ground temperature the lowest BARO instance logs, read row by row
/// (no copy of the column).
fn baro_gnd_temp(log: &Log) -> Option<f64> {
    let b = log
        .messages
        .values()
        .filter(|t| t.base == "BARO" && t.has_num("GndTemp"))
        .min_by_key(|t| t.instance.unwrap_or(0))?;
    (0..b.time.len()).filter_map(|i| b.num_at("GndTemp", i)).find(|v| v.is_finite() && *v > -60.0 && *v < 90.0)
}

/// The first finite POS.Alt (the field's altitude, m), else 0.
fn field_alt(log: &Log) -> f64 {
    log.messages
        .get("POS")
        .and_then(|p| (0..p.time.len()).filter_map(|i| p.num_at("Alt", i)).find(|v| v.is_finite()))
        .unwrap_or(0.0)
}

#[allow(clippy::too_many_arguments)]
fn compute_fit(
    log: &Log,
    armed_only: bool,
    window_override: Option<(f64, f64)>,
    kept: Option<&[(f64, f64)]>,
    temp_source: TempSource,
    custom_temp_c: f64,
    q_wind: f64,
) -> Result<FitResult, String> {
    let mut arsps: Vec<_> = log.messages.values().filter(|t| t.base == "ARSP" && t.has_num("DiffPress")).collect();
    if arsps.is_empty() {
        return Err("No airspeed sensor (ARSP.DiffPress) messages in this log.".into());
    }
    arsps.sort_by_key(|t| t.instance.unwrap_or(0));

    let baro = log
        .messages
        .values()
        .filter(|t| t.base == "BARO" && t.has_num("Press"))
        .min_by_key(|t| t.instance.unwrap_or(0))
        .ok_or("No barometer (BARO.Press) messages in this log.")?;
    let baro_p = baro.num("Press").ok_or("BARO.Press missing.")?;

    let pos =
        log.messages.get("POS").filter(|t| t.has_num("RelHomeAlt")).ok_or("No POS.RelHomeAlt messages in this log.")?;
    let pos_rel = pos.num("RelHomeAlt").ok_or("POS.RelHomeAlt missing.")?;

    // The lowest-numbered EKF core, as WebTools selects by default.
    let lowest = |base: &str, fields: &[&str]| {
        log.messages
            .values()
            .filter(|t| t.base == base && fields.iter().all(|f| t.has_num(f)))
            .min_by_key(|t| t.instance.unwrap_or(0))
    };
    let ekf = lowest("XKF1", &["VN", "VE"])
        .map(|t| (t, "XKF2"))
        .or_else(|| lowest("NKF1", &["VN", "VE"]).map(|t| (t, "NKF2")));
    let mut ekf_wind_src: Option<(&[f64], Vec<f64>, Vec<f64>)> = None;
    let (vel_source, v_t, v_n, v_e, v_d): (String, &[f64], Vec<f64>, Vec<f64>, Vec<f64>) =
        if let Some((t, wind_base)) = ekf {
            let vn = t.num("VN").unwrap().into_owned();
            let ve = t.num("VE").unwrap().into_owned();
            let vd = t.num("VD").map(|v| v.into_owned()).unwrap_or_else(|| vec![0.0; t.time.len()]);
            let core = t.instance.unwrap_or(0);
            if let Some(w) = log.messages.values().find(|w| {
                w.base == wind_base && w.instance.unwrap_or(0) == core && w.has_num("VWN") && w.has_num("VWE")
            }) {
                ekf_wind_src = Some((&w.time, w.num("VWN").unwrap().into_owned(), w.num("VWE").unwrap().into_owned()));
            }
            (format!("{} core {core}", t.base), &t.time, vn, ve, vd)
        } else if let Some(t) = lowest("GPS", &["Spd", "GCrs"]) {
            let spd = t.num("Spd").unwrap();
            let crs = t.num("GCrs").unwrap();
            let vz = t.num("VZ");
            let vn: Vec<f64> = spd.iter().zip(crs.iter()).map(|(s, c)| s * c.to_radians().cos()).collect();
            let ve: Vec<f64> = spd.iter().zip(crs.iter()).map(|(s, c)| s * c.to_radians().sin()).collect();
            let vd: Vec<f64> = vz.map(|v| v.iter().copied().collect()).unwrap_or_else(|| vec![0.0; t.time.len()]);
            (t.name.clone(), &t.time, vn, ve, vd)
        } else {
            return Err("No velocity source (XKF1, NKF1, or GPS) in this log.".into());
        };

    let field_alt_m = field_alt(log);
    let ground_temp_c = match temp_source {
        TempSource::Isa => isa_temperature_at_alt_c(field_alt_m),
        TempSource::BaroGndTemp => baro_gnd_temp(log).unwrap_or_else(|| isa_temperature_at_alt_c(field_alt_m)),
        TempSource::Custom => custom_temp_c,
    };

    let dp_cols: Vec<_> = arsps.iter().filter_map(|t| t.num("DiffPress")).collect();
    let armed = if armed_only { crate::pid_review::armed_spans(log) } else { Vec::new() };
    let (lo, hi) = window_override.unwrap_or_else(|| {
        if armed_only {
            armed.first().copied().map(|(a, _)| (a, armed.last().unwrap().1)).unwrap_or((log.t_min, log.t_max))
        } else {
            (log.t_min, log.t_max)
        }
    });
    // A sensor with pressure for under half as many samples as the best one (unplugged, a
    // disabled backup) is left out and listed: a sample needs every fitted sensor's pressure.
    let reads = |s: usize| {
        arsps[s]
            .time
            .iter()
            .zip(dp_cols[s].iter())
            .filter(|&(&t, &dp)| t >= lo && t <= hi && dp.is_finite() && dp > 0.5)
            .count()
    };
    let counts: Vec<usize> = (0..arsps.len()).map(reads).collect();
    let best = counts.iter().copied().max().unwrap_or(0);
    let used: Vec<usize> = (0..arsps.len()).filter(|&s| counts[s] > 0 && 2 * counts[s] >= best).collect();
    let param_of = |s: usize| {
        let inst = arsps[s].instance.unwrap_or(0).max(0) as usize;
        let suffix = if inst == 0 { String::new() } else { (inst + 1).to_string() };
        format!("ARSPD{suffix}_RATIO")
    };
    let skipped: Vec<String> = (0..arsps.len()).filter(|s| !used.contains(s)).map(param_of).collect();
    let Some(&r) = used.first() else {
        return Err("No airspeed sensor reads a differential pressure in this time.".into());
    };
    // The first sensor fitted sets the time grid; the others are interpolated onto it.
    let ref_t = &arsps[r].time;
    let window = window_override.unwrap_or_else(|| auto_window(ref_t, &dp_cols[r], lo, hi).unwrap_or((lo, hi)));

    let mut ts = Vec::new();
    let mut vn = Vec::new();
    let mut ve = Vec::new();
    let mut vd = Vec::new();
    let mut u_list = vec![Vec::new(); used.len()];
    let mut e2t_sum = 0.0;
    for (i, &ti) in ref_t.iter().enumerate() {
        if ti < window.0 || ti > window.1 {
            continue;
        }
        if armed_only && !armed.is_empty() && !armed.iter().any(|&(a, b)| ti >= a && ti <= b) {
            continue;
        }
        if !crate::time_filter::shows(kept, ti) {
            continue;
        }
        let vni = interp(v_t, &v_n, ti);
        let vei = interp(v_t, &v_e, ti);
        let vdi = interp(v_t, &v_d, ti);
        let press = interp(&baro.time, &baro_p, ti);
        let rel_alt = interp(&pos.time, &pos_rel, ti);
        if !(vni.is_finite() && vei.is_finite() && vdi.is_finite() && press.is_finite() && rel_alt.is_finite()) {
            continue;
        }
        let mut dps = Vec::with_capacity(used.len());
        let mut ok = true;
        for &s in &used {
            let dp = if s == r { dp_cols[r][i] } else { interp(&arsps[s].time, &dp_cols[s], ti) };
            if !dp.is_finite() || dp <= 0.5 {
                ok = false;
                break;
            }
            dps.push(dp);
        }
        if !ok {
            continue;
        }
        let temp = air_temperature_c(ground_temp_c, rel_alt);
        let e2t = eas2tas(press, temp);
        ts.push(ti);
        vn.push(vni);
        ve.push(vei);
        vd.push(vdi);
        e2t_sum += e2t;
        for (s, dp) in dps.into_iter().enumerate() {
            u_list[s].push(dp.sqrt() * e2t);
        }
    }

    if ts.len() < 4 {
        return Err(format!("Not enough valid airspeed samples in window (found {}).", ts.len()));
    }
    let mean_eas2tas = e2t_sum / ts.len() as f64;
    let mut seeds = Vec::with_capacity(used.len());
    for u in &u_list {
        seeds.push(calibrate(&vn, &ve, &vd, u)?);
    }

    let cf = calibrate_combined(&ts, &vn, &ve, &vd, &u_list, &seeds, q_wind);
    let (t_dec, wind_ne, wind_drift, d_truth, combined) = (cf.t, cf.wind_ne, cf.wind_drift, cf.d_truth, cf.sensors);
    let n_dec = t_dec.len();
    let ekf_wind =
        ekf_wind_src.map(|(wt, wn, we)| t_dec.iter().map(|&t| [interp(wt, &wn, t), interp(wt, &we, t)]).collect());
    let wind_mean = [
        wind_ne.iter().map(|w| w[0]).sum::<f64>() / n_dec.max(1) as f64,
        wind_ne.iter().map(|w| w[1]).sum::<f64>() / n_dec.max(1) as f64,
    ];

    let mut sensors = Vec::with_capacity(used.len());
    for (s, &a) in used.iter().enumerate() {
        let param_name = param_of(a);
        let logged_ratio = log.params.get(&param_name).map_or(2.0, |p| p.value);
        let cs = combined[s].clone();
        let logged_tas: Vec<f64> = cs.u.iter().map(|u| logged_ratio.max(0.0).sqrt() * u).collect();
        sensors.push(SensorResult {
            param_name,
            logged_ratio,
            ratio: cs.ratio,
            // The smoother's error takes its wind as exact; the constant-wind fit's counts
            // how well wind and ratio separate. The larger is shown.
            ratio_stderr: if seeds[s].ratio_stderr.is_finite() && cs.ratio_stderr.is_finite() {
                cs.ratio_stderr.max(seeds[s].ratio_stderr)
            } else {
                f64::NAN
            },
            residual_rms: cs.residual_rms,
            course_spread_deg: seeds[s].course_spread_deg,
            notes: seeds[s].notes.clone(),
            pred: cs.pred,
            logged_tas,
            resid: cs.resid,
        });
    }

    Ok(FitResult {
        t: t_dec,
        wind_ne,
        wind_mean,
        wind_drift,
        ekf_wind,
        d_truth,
        field_alt_m,
        ground_temp_c,
        mean_eas2tas,
        density_alt_m: density_altitude_m(mean_eas2tas),
        vel_source,
        window,
        n_samples: n_dec,
        sensors,
        skipped,
    })
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(cur) = st.current_log() else {
        ui.label(RichText::new("Open a DataFlash log with ARSP data to calibrate airspeed ratios.").weak());
        return;
    };
    if cur.is_live() {
        ui.label(RichText::new(format!("Airspeed Fit {}", crate::tool_hints::LIVE_NO_DATAFLASH)).weak());
        return;
    }
    let log_arc = Arc::clone(&cur.log);
    let log_key = cur.key();
    let offset = cur.offset();
    let clock = st.clock();
    let help = &mut st.help_request;
    let sources_request = &mut st.plot_sources_request;
    let af = &mut st.airspeed_fit;
    if af.field.as_ref().is_none_or(|f| f.0 != log_key) {
        af.field = Some((log_key, baro_gnd_temp(&log_arc), field_alt(&log_arc)));
    }
    let (baro_temp, field_alt_m) = af.field.as_ref().map_or((None, 0.0), |f| (f.1, f.2));

    ui.horizontal_wrapped(|ui| {
        crate::help::button(ui, "Tuning tools", help);
        cluster(ui, "View", |ui| {
            crate::util::segmented_value(
                ui,
                &mut af.plot_tab,
                &[
                    (PlotTab::Airspeed, "Airspeed", "Ground-implied |Vg - W| vs fitted and logged TAS"),
                    (PlotTab::Residual, "Residual", "|Vg - W| minus fitted TAS"),
                    (
                        PlotTab::Wind,
                        "Wind",
                        "Smoothed horizontal wind speed and N/E components, beside the EKF's own wind (dashed)",
                    ),
                ],
            );
        });
        crate::tool_hints::data_group(
            ui,
            &mut af.armed_only,
            &mut af.plot_range_only,
            sources_request,
            crate::tool_sources::Tool::AirspeedFit,
            |_| {},
        );
        cluster(ui, "Temperature", |ui| {
            egui::ComboBox::from_id_salt("af-temp-src")
                .selected_text(af.temp_source.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut af.temp_source, TempSource::Isa, "ISA");
                    if let Some(gt) = baro_temp {
                        ui.selectable_value(
                            &mut af.temp_source,
                            TempSource::BaroGndTemp,
                            format!("BARO.GndTemp ({gt:.1} °C)"),
                        );
                    }
                    ui.selectable_value(&mut af.temp_source, TempSource::Custom, "Custom");
                })
                .response
                .on_hover_text("Source of the ground temperature used for EAS2TAS");
            let mut t_disp = match af.temp_source {
                TempSource::Isa => isa_temperature_at_alt_c(field_alt_m),
                TempSource::BaroGndTemp => baro_temp.unwrap_or_else(|| isa_temperature_at_alt_c(field_alt_m)),
                TempSource::Custom => af.custom_temp_c,
            };
            if ui
                .add(egui::DragValue::new(&mut t_disp).range(-50.0..=60.0).speed(0.5).suffix(" °C"))
                .on_hover_text("Ground temperature used for EAS2TAS density correction")
                .changed()
            {
                af.temp_source = TempSource::Custom;
                af.custom_temp_c = t_disp;
            }
        });
        cluster(ui, "Wind", |ui| {
            ui.add(egui::DragValue::new(&mut af.q_wind).range(0.001..=0.5).speed(0.002).suffix(" m/s/√s"))
                .on_hover_text("Wind random-walk process noise for the EKF/RTS smoother");
        });
        crate::tool_hints::time_axes(ui, &mut af.fit, &mut st.shared, &mut st.settings.link_tool_time);
    });

    let range_opt = crate::tool_hints::pane_range(st, st.airspeed_fit.plot_range_only);
    let win_log = range_opt
        .filter(|(from, _)| *from == crate::tool_hints::RangeFrom::PlotView)
        .map(|(_, (a, b))| (a - offset, b - offset));
    // The plots' filter goes with their range, as in MAGFit and PID Review.
    let use_plot = st.airspeed_fit.plot_range_only;
    let filter = if use_plot { st.shared.filter.clone() } else { Default::default() };
    let filter_key = filter.key();
    let af = &mut st.airspeed_fit;
    let key: CacheKey = (
        log_key,
        af.armed_only,
        win_log.map(|(a, b)| (a.to_bits(), b.to_bits())),
        filter_key,
        af.temp_source as u8,
        af.custom_temp_c.to_bits(),
        af.q_wind.to_bits(),
    );

    if let Some((jk, rx)) = &af.job {
        match rx.try_recv() {
            Ok(res) => {
                af.shown = Some((jk.clone(), res));
                af.job = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => af.job = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    let up_to_date = af.shown.as_ref().is_some_and(|(k, _)| *k == key);
    let running = af.job.as_ref().is_some_and(|(k, _)| *k == key);
    // At once only for the first job: then one per pause in dragging or panning, not one
    // per frame.
    let first = af.shown.is_none() && af.job.is_none();
    if !up_to_date && !running && af.settle.ready(&key, first, ui.ctx()) {
        let (tx, rx) = mpsc::channel();
        let armed_only = af.armed_only;
        let temp_source = af.temp_source;
        let custom_temp_c = af.custom_temp_c;
        let q_wind = af.q_wind;
        let jk = key.clone();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let res = crate::util::guarded("Airspeed Fit", || {
                let kept = crate::time_filter::of_log(&filter, &log_arc);
                compute_fit(&log_arc, armed_only, win_log, kept.as_deref(), temp_source, custom_temp_c, q_wind)
            });
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        af.job = Some((jk, rx));
    }

    if af.job.is_some() || !up_to_date {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Fitting airspeed ratio…");
        });
    }

    let Some((shown_key, result)) = &af.shown else { return };
    let fit = match result {
        Ok(f) => f,
        Err(e) => {
            ui.label(RichText::new(e).color(ui.visuals().warn_fg_color));
            return;
        }
    };

    // The settings the result shown was worked out with, not the pane's as they are now.
    let armed = if shown_key.1 { "armed only" } else { "" };
    let filter_note = shown_key.3.note();
    let from = crate::tool_hints::result_from(shown_key.2);
    crate::tool_hints::range_pill(
        ui,
        from,
        (fit.window.0 + offset, fit.window.1 + offset),
        &clock,
        &[armed, filter_note.as_deref().unwrap_or("")],
    );
    ui.label(
        RichText::new(format!(
            "Source: {} · {} samples · Field alt {:.0} m · Ground temp {:.1} °C · EAS2TAS {:.3} (density alt {:.0} m) · Wind mean ({:.1}, {:.1}) m/s, drift {:.1} m/s",
            fit.vel_source,
            fit.n_samples,
            fit.field_alt_m,
            fit.ground_temp_c,
            fit.mean_eas2tas,
            fit.density_alt_m,
            fit.wind_mean[0],
            fit.wind_mean[1],
            fit.wind_drift
        ))
        .small()
        .weak(),
    );

    let mut export_text = None;
    ui.horizontal_wrapped(|ui| {
        egui::Grid::new("airspeed-fit-grid").striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
            for h in ["Parameter", "Logged", "Fitted (±stderr)", "Change", "RMS (m/s)", "Course spread"] {
                ui.strong(h);
            }
            ui.end_row();
            for s in &fit.sensors {
                ui.label(RichText::new(&s.param_name).monospace());
                ui.label(format!("{:.4}", s.logged_ratio));
                let se = if s.ratio_stderr.is_finite() { format!("±{:.4}", s.ratio_stderr) } else { "—".into() };
                ui.strong(format!("{:.4} ({se})", s.ratio)).on_hover_text(
                    "Standard error: the larger of the time-varying-wind fit's (which takes its wind as \
                     exact) and the constant-wind fit's (which counts how well wind and ratio separate)",
                );
                let pct = if s.logged_ratio > 0.0 { (s.ratio / s.logged_ratio - 1.0) * 100.0 } else { 0.0 };
                ui.label(format!("{pct:+.1}%"));
                ui.label(format!("{:.2}", s.residual_rms));
                ui.label(format!("{:.0}°", s.course_spread_deg));
                ui.end_row();
            }
        });
        // Only ratios ArduPilot can use: a fit that failed has nothing to save.
        let usable: Vec<&SensorResult> = fit.sensors.iter().filter(|s| s.ratio.is_finite() && s.ratio > 0.0).collect();
        let export = ui
            .add_enabled(!usable.is_empty(), egui::Button::new("Export .param…"))
            .on_hover_text("Save fitted ARSPD*_RATIO parameters")
            .on_disabled_hover_text("No sensor has a positive fitted ratio to save");
        if export.clicked() {
            let mut txt = String::new();
            for s in usable {
                txt.push_str(&format!("{},{:.4}\n", s.param_name, s.ratio));
            }
            export_text = Some(txt);
        }
    });

    if let Some(text) = export_text {
        if let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Save)
            .add_filter("Parameters", &["param"])
            .set_file_name("airspeed_ratio.param")
            .save_file()
            .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
        {
            match crate::util::write_atomic(&p, text.as_bytes()) {
                Err(e) => st.notices.push((format!("Could not write {}: {e}", p.display()), true)),
                Ok(()) => st.notices.push((format!("Saved {}", p.display()), false)),
            }
        }
    }

    for p in &fit.skipped {
        let what = format!("{p}: not fitted; its sensor reads no differential pressure for most of this time");
        ui.label(RichText::new(what).small().color(ui.visuals().warn_fg_color));
    }
    for s in &fit.sensors {
        for n in &s.notes {
            ui.label(RichText::new(format!("{}: {n}", s.param_name)).small().color(ui.visuals().warn_fg_color));
        }
    }

    let dark = ui.visuals().dark_mode;
    let truth_col = if dark { Color32::WHITE } else { Color32::BLACK };
    let plot_tab = af.plot_tab;
    let fit_view = std::mem::take(&mut af.fit);
    let h = ui.available_height().max(150.0);
    let plot = Plot::new("airspeed-fit-plot")
        .height(h)
        .x_axis_label("time (s)")
        .y_axis_label(match plot_tab {
            PlotTab::Airspeed => "TAS (m/s)",
            PlotTab::Residual => "residual (m/s)",
            PlotTab::Wind => "wind (m/s)",
        })
        .label_formatter(hover_values("", decimals(2, " s"), decimals(2, " m/s")));
    TimeLink::new(&st.shared, &st.settings, 0.0).show(&mut st.shared, ui, plot, |pu| {
        if fit_view {
            pu.set_auto_bounds(egui::Vec2b::TRUE);
        }
        match plot_tab {
            PlotTab::Airspeed => {
                let pts: Vec<[f64; 2]> = fit.t.iter().zip(&fit.d_truth).map(|(&t, &d)| [t + offset, d]).collect();
                pu.add(Line::new("|Vg - W|", PlotPoints::from(pts)).color(truth_col).width(1.5));
                for (i, s) in fit.sensors.iter().enumerate() {
                    let col = series_color(PALETTE[i % PALETTE.len()], dark);
                    let fitted: Vec<[f64; 2]> = fit.t.iter().zip(&s.pred).map(|(&t, &v)| [t + offset, v]).collect();
                    pu.add(
                        Line::new(format!("{} (fitted)", s.param_name), PlotPoints::from(fitted)).color(col).width(1.8),
                    );
                    let logged: Vec<[f64; 2]> =
                        fit.t.iter().zip(&s.logged_tas).map(|(&t, &v)| [t + offset, v]).collect();
                    pu.add(
                        Line::new(format!("{} (logged)", s.param_name), PlotPoints::from(logged))
                            .color(col.gamma_multiply(0.6))
                            .style(LineStyle::dashed_dense())
                            .width(1.2),
                    );
                }
            }
            PlotTab::Residual => {
                pu.add(HLine::new("0", 0.0).color(Color32::from_gray(120)).style(LineStyle::dashed_dense()).width(1.0));
                for (i, s) in fit.sensors.iter().enumerate() {
                    let col = series_color(PALETTE[i % PALETTE.len()], dark);
                    let pts: Vec<[f64; 2]> = fit.t.iter().zip(&s.resid).map(|(&t, &v)| [t + offset, v]).collect();
                    pu.add(Line::new(&s.param_name, PlotPoints::from(pts)).color(col).width(1.5));
                }
            }
            PlotTab::Wind => {
                let spd: Vec<[f64; 2]> =
                    fit.t.iter().zip(&fit.wind_ne).map(|(&t, w)| [t + offset, w[0].hypot(w[1])]).collect();
                let wn: Vec<[f64; 2]> = fit.t.iter().zip(&fit.wind_ne).map(|(&t, w)| [t + offset, w[0]]).collect();
                let we: Vec<[f64; 2]> = fit.t.iter().zip(&fit.wind_ne).map(|(&t, w)| [t + offset, w[1]]).collect();
                pu.add(Line::new("Speed", PlotPoints::from(spd)).color(truth_col).width(1.8));
                let (n_col, e_col) = (series_color(PALETTE[0], dark), series_color(PALETTE[1], dark));
                pu.add(Line::new("North (Wn)", PlotPoints::from(wn)).color(n_col).width(1.4));
                pu.add(Line::new("East (We)", PlotPoints::from(we)).color(e_col).width(1.4));
                // The EKF's own wind, dashed in the same colors, for comparison.
                if let Some(ekf) = &fit.ekf_wind {
                    let line = |k: usize| -> Vec<[f64; 2]> {
                        fit.t
                            .iter()
                            .zip(ekf)
                            .filter(|(_, w)| w[k].is_finite())
                            .map(|(&t, w)| [t + offset, w[k]])
                            .collect()
                    };
                    for (name, k, col) in [("EKF North", 0, n_col), ("EKF East", 1, e_col)] {
                        pu.add(
                            Line::new(name, PlotPoints::from(line(k)))
                                .color(col.gamma_multiply(0.6))
                                .style(LineStyle::dashed_dense())
                                .width(1.2),
                        );
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atmosphere_matches_isa() {
        assert!((isa_temperature_at_alt_c(0.0) - 15.0).abs() < 1e-9);
        assert!((eas2tas(101325.0, 15.0) - 1.0).abs() < 0.002);
        assert!(density_altitude_m(1.0).abs() < 1.0);
        assert!(eas2tas(80000.0, 25.0) > 1.1);
    }

    #[test]
    fn recovers_constant_wind_and_ratio() {
        let true_ratio = 2.15_f64;
        let true_k = true_ratio.sqrt();
        let (wn_true, we_true) = (4.0, -3.0);
        let n = 200;
        let (mut vn, mut ve, mut vd, mut u) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for i in 0..n {
            let hdg = (i as f64 / n as f64) * std::f64::consts::TAU * 2.0;
            let tas_h = 18.0 + 3.0 * (hdg * 1.5).sin();
            let vdi = 0.5 * hdg.sin();
            vn.push(tas_h * hdg.cos() + wn_true);
            ve.push(tas_h * hdg.sin() + we_true);
            vd.push(vdi);
            u.push(tas_h.hypot(vdi) / true_k);
        }
        let fit = calibrate(&vn, &ve, &vd, &u).unwrap();
        assert!((fit.ratio - true_ratio).abs() < 1e-6, "ratio {}", fit.ratio);
        assert!((fit.wind_ne[0] - wn_true).abs() < 1e-5, "wn {}", fit.wind_ne[0]);
        assert!((fit.wind_ne[1] - we_true).abs() < 1e-5, "we {}", fit.wind_ne[1]);
        assert!(fit.residual_rms < 1e-6);
    }

    /// No samples, or a NaN or infinite input: no panic, and no density from a bad input.
    #[test]
    fn empty_and_bad_inputs_are_safe() {
        let seed = ConstWindFit {
            ratio: 2.0,
            k: 2.0_f64.sqrt(),
            ratio_stderr: 0.0,
            wind_ne: [0.0; 2],
            residual_rms: 0.0,
            course_spread_deg: 0.0,
            notes: Vec::new(),
        };
        let fit = calibrate_combined(&[], &[], &[], &[], &[Vec::new()], &[seed], 0.1);
        assert!(fit.t.is_empty() && fit.wind_ne.is_empty());
        assert_eq!(eas2tas(f64::NAN, 15.0), 1.0);
        assert_eq!(eas2tas(101_325.0, f64::INFINITY), 1.0);
    }

    /// A straight leg (wind and ratio can't be told apart) and noisy data: the fit stays
    /// finite, and a seed whose wind came out NaN doesn't poison the combined fit's start.
    #[test]
    fn straight_flight_and_a_nan_seed_stay_finite() {
        let k = 2.0_f64.sqrt();
        let n = 200;
        let t: Vec<f64> = (0..n).map(|i| i as f64 * 0.5).collect();
        let vn: Vec<f64> = (0..n).map(|i| 22.0 + 0.3 * ((i * 7919) % 13) as f64 / 13.0).collect();
        let ve = vec![0.0; n];
        let vd = vec![0.0; n];
        let u: Vec<f64> = (0..n).map(|i| (20.0 + 0.4 * ((i * 104_729) % 11) as f64 / 11.0) / k).collect();
        let fit = calibrate(&vn, &ve, &vd, &u).unwrap();
        assert!(fit.k.is_finite() && fit.wind_ne.iter().all(|w| w.is_finite()), "{:?} {}", fit.wind_ne, fit.k);

        let mut bad = calibrate(&vn, &ve, &vd, &u).unwrap();
        bad.wind_ne = [f64::NAN, f64::NAN];
        let u_list = vec![u.clone(), u];
        let cf = calibrate_combined(&t, &vn, &ve, &vd, &u_list, &[fit, bad], 0.05);
        assert!(cf.wind_ne.iter().all(|w| w[0].is_finite() && w[1].is_finite()));
    }

    /// A long gap between two legs (disarmed, or filtered out) lets the wind change by as much
    /// as that time allows, rather than by one sample step's worth.
    #[test]
    fn the_wind_may_change_across_a_gap() {
        let k = 2.0_f64.sqrt();
        let mut t = Vec::new();
        let (mut vn, mut ve, mut vd, mut u) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (start, wind) in [(0.0, [4.0, 0.0]), (1800.0, [-4.0, 1.0])] {
            for i in 0..240 {
                let ti = start + i as f64 * 0.5;
                let hdg = i as f64 * 0.5 * 0.25;
                t.push(ti);
                vn.push(20.0 * f64::cos(hdg) + wind[0]);
                ve.push(20.0 * f64::sin(hdg) + wind[1]);
                vd.push(0.0);
                u.push(20.0 / k);
            }
        }
        let u_list = vec![u];
        let seed = calibrate(&vn, &ve, &vd, &u_list[0]).unwrap();
        let cf = calibrate_combined(&t, &vn, &ve, &vd, &u_list, &[seed], 0.05);
        let (first, last) = (cf.wind_ne[0], *cf.wind_ne.last().unwrap());
        let near = |w: [f64; 2], want: [f64; 2]| (w[0] - want[0]).hypot(w[1] - want[1]) < 0.5;
        assert!(near(first, [4.0, 0.0]) && near(last, [-4.0, 1.0]), "{first:?} {last:?}");
        assert!((cf.sensors[0].ratio - 2.0).abs() < 0.05, "{}", cf.sensors[0].ratio);
    }

    /// A backup sensor that reads nothing (unplugged, disabled) is left out and listed, and the
    /// other is fitted as if it were alone.
    #[test]
    fn a_sensor_without_pressure_is_left_out() {
        use logcore::{Column, FieldMeta, LogFormat, MsgTable};
        let table =
            |name: &str, base: &str, instance: Option<i64>, fields: &[(&str, Vec<f64>)], time: &[f64]| MsgTable {
                name: name.into(),
                base: base.into(),
                instance,
                fields: fields.iter().map(|(n, _)| FieldMeta { name: n.to_string(), ..Default::default() }).collect(),
                columns: fields.iter().map(|(_, v)| Column::Num(v.clone())).collect(),
                time: time.to_vec(),
            };
        let (ratio, press, alt) = (2.0_f64, 95_000.0, 500.0);
        let e2t = eas2tas(press, air_temperature_c(isa_temperature_at_alt_c(alt), 0.0));
        let t: Vec<f64> = (0..600).map(|i| i as f64 * 0.2).collect();
        let (wind, tas) = ([3.0, -2.0], 20.0);
        let hdg: Vec<f64> = t.iter().map(|ti| ti * 0.1).collect();
        let vn: Vec<f64> = hdg.iter().map(|h| tas * h.cos() + wind[0]).collect();
        let ve: Vec<f64> = hdg.iter().map(|h| tas * h.sin() + wind[1]).collect();
        let spd: Vec<f64> = vn.iter().zip(&ve).map(|(n, e)| n.hypot(*e)).collect();
        let crs: Vec<f64> = vn.iter().zip(&ve).map(|(n, e)| e.atan2(*n).to_degrees()).collect();
        let dp = (tas / (ratio.sqrt() * e2t)).powi(2);
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.t_min = 0.0;
        log.t_max = *t.last().unwrap();
        let n = t.len();
        for m in [
            table("ARSP[0]", "ARSP", Some(0), &[("DiffPress", vec![dp; n])], &t),
            table("ARSP[1]", "ARSP", Some(1), &[("DiffPress", vec![0.0; n])], &t),
            table("BARO", "BARO", None, &[("Press", vec![press; n])], &t),
            table("POS", "POS", None, &[("RelHomeAlt", vec![0.0; n]), ("Alt", vec![alt; n])], &t),
            table("GPS", "GPS", None, &[("Spd", spd), ("GCrs", crs), ("VZ", vec![0.0; n])], &t),
        ] {
            log.messages.insert(m.name.clone(), m);
        }
        let fit = compute_fit(&log, false, None, None, TempSource::Isa, 15.0, 0.05).unwrap();
        assert_eq!(fit.skipped, ["ARSPD2_RATIO"]);
        assert_eq!(fit.sensors.len(), 1);
        assert_eq!(fit.sensors[0].param_name, "ARSPD_RATIO");
        assert!((fit.sensors[0].ratio - ratio).abs() < 0.02, "{}", fit.sensors[0].ratio);
    }

    #[test]
    fn recovers_drifting_wind_two_sensors() {
        let (r1, r2) = (2.0_f64, 1.8_f64);
        let (k1, k2) = (r1.sqrt(), r2.sqrt());
        let n = 240;
        let mut t = Vec::new();
        let (mut vn, mut ve, mut vd) = (Vec::new(), Vec::new(), Vec::new());
        let (mut u1, mut u2) = (Vec::new(), Vec::new());
        for i in 0..n {
            let ti = i as f64 * 0.5;
            t.push(ti);
            let hdg = ti * 0.25;
            let tas = 20.0;
            let wn = 2.0 + 0.03 * ti;
            let we = -1.5;
            vn.push(tas * hdg.cos() + wn);
            ve.push(tas * hdg.sin() + we);
            vd.push(0.0);
            u1.push(tas / k1);
            u2.push(tas / k2);
        }
        let u_list = vec![u1, u2];
        let s1 = calibrate(&vn, &ve, &vd, &u_list[0]).unwrap();
        let s2 = calibrate(&vn, &ve, &vd, &u_list[1]).unwrap();
        let cf = calibrate_combined(&t, &vn, &ve, &vd, &u_list, &[s1, s2], 0.05);
        let (drift, res) = (cf.wind_drift, cf.sensors);
        assert!((res[0].ratio - r1).abs() < 0.05, "r1 {}", res[0].ratio);
        assert!((res[1].ratio - r2).abs() < 0.05, "r2 {}", res[1].ratio);
        assert!(drift > 0.5, "expected nonzero wind drift, got {drift}");
    }
}
