//! Embedded NOAA World Magnetic Model 2025 (WMM2025) geomagnetic field synthesis.
//!
//! Computes expected Earth magnetic field vector `[N, E, D]` (milligauss), total intensity,
//! declination, and inclination from geodetic `(lat_deg, lon_deg, alt_m)` and decimal year.

use std::sync::OnceLock;

const WMM2025_COF: &str = include_str!("../assets/WMM2025.COF");
const MAX_DEG: usize = 12;

struct Coeffs {
    epoch: f64,
    g: [[f64; MAX_DEG + 1]; MAX_DEG + 1],
    h: [[f64; MAX_DEG + 1]; MAX_DEG + 1],
    dg: [[f64; MAX_DEG + 1]; MAX_DEG + 1],
    dh: [[f64; MAX_DEG + 1]; MAX_DEG + 1],
}

fn coeffs() -> &'static Coeffs {
    static CACHE: OnceLock<Coeffs> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut epoch = 2025.0;
        let mut g = [[0.0; MAX_DEG + 1]; MAX_DEG + 1];
        let mut h = [[0.0; MAX_DEG + 1]; MAX_DEG + 1];
        let mut dg = [[0.0; MAX_DEG + 1]; MAX_DEG + 1];
        let mut dh = [[0.0; MAX_DEG + 1]; MAX_DEG + 1];
        for (idx, line) in WMM2025_COF.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("999999") {
                continue;
            }
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if idx == 0 {
                if let Some(ep) = parts.first().and_then(|s| s.parse::<f64>().ok()) {
                    epoch = ep;
                }
                continue;
            }
            if parts.len() < 6 {
                continue;
            }
            let (Ok(n), Ok(m)) = (parts[0].parse::<usize>(), parts[1].parse::<usize>()) else {
                continue;
            };
            if n > MAX_DEG || m > n {
                continue;
            }
            if let (Ok(gnm), Ok(hnm), Ok(dgnm), Ok(dhnm)) =
                (parts[2].parse::<f64>(), parts[3].parse::<f64>(), parts[4].parse::<f64>(), parts[5].parse::<f64>())
            {
                g[n][m] = gnm;
                h[n][m] = hnm;
                dg[n][m] = dgnm;
                dh[n][m] = dhnm;
            }
        }
        Coeffs { epoch, g, h, dg, dh }
    })
}

#[derive(Clone, Copy, Debug)]
pub struct WmmField {
    /// Expected magnetic field vector `[North, East, Down]` in milligauss (mG).
    pub ned_mg: [f64; 3],
    /// Total magnetic field intensity `|B|` in milligauss (mG).
    #[cfg_attr(not(test), allow(dead_code))]
    pub norm_mg: f64,
    /// Magnetic declination (degrees, positive East).
    pub decl_deg: f64,
    /// Magnetic inclination / dip (degrees, positive Down).
    pub incl_deg: f64,
}

/// Evaluate WMM2025 at WGS-84 geodetic `(lat_deg, lon_deg, alt_m)` and `decimal_year`.
pub fn field_ned(lat_deg: f64, lon_deg: f64, alt_m: f64, decimal_year: f64) -> WmmField {
    let c = coeffs();
    let dt = (decimal_year - c.epoch).clamp(-5.0, 10.0);

    // WGS-84 ellipsoid (km) and WMM reference sphere radius (km).
    const A: f64 = 6378.137;
    const B: f64 = 6_356.752_314_2;
    const E2: f64 = 1.0 - (B * B) / (A * A);
    const RE: f64 = 6371.2;

    let alt_km = alt_m * 1e-3;
    let lat = lat_deg.clamp(-89.9999, 89.9999).to_radians();
    let lon = lon_deg.to_radians();
    let (s_gd, c_gd) = lat.sin_cos();

    let rc = A / (1.0 - E2 * s_gd * s_gd).sqrt();
    let p_cyl = (rc + alt_km) * c_gd;
    let z_cyl = (rc * (1.0 - E2) + alt_km) * s_gd;
    let r = p_cyl.hypot(z_cyl);
    let s_gc = z_cyl / r; // sin(geocentric latitude)
    let c_gc = p_cyl / r; // cos(geocentric latitude)

    // Schmidt quasi-normalized associated Legendre functions P[n][m] and dP[n][m]/d(phi_gc).
    let mut p = [[0.0f64; MAX_DEG + 1]; MAX_DEG + 1];
    let mut dp = [[0.0f64; MAX_DEG + 1]; MAX_DEG + 1];
    p[0][0] = 1.0;
    dp[0][0] = 0.0;
    for n in 1..=MAX_DEG {
        for m in 0..=n {
            if n == m {
                p[n][n] = c_gc * p[n - 1][n - 1];
                dp[n][n] = c_gc * dp[n - 1][n - 1] - s_gc * p[n - 1][n - 1];
                if n > 1 {
                    let k = ((2 * n - 1) as f64 / (2 * n) as f64).sqrt();
                    p[n][n] *= k;
                    dp[n][n] *= k;
                }
            } else {
                let nf = n as f64;
                let mf = m as f64;
                let c1 = (2.0 * nf - 1.0) / (nf * nf - mf * mf).sqrt();
                let mut val = c1 * s_gc * p[n - 1][m];
                let mut dval = c1 * (s_gc * dp[n - 1][m] + c_gc * p[n - 1][m]);
                if n >= 2 && m <= n - 2 {
                    let c2 = (((nf - 1.0) * (nf - 1.0) - mf * mf) / (nf * nf - mf * mf)).sqrt();
                    val -= c2 * p[n - 2][m];
                    dval -= c2 * dp[n - 2][m];
                }
                p[n][m] = val;
                dp[n][m] = dval;
            }
        }
    }

    // Precompute cos(m * lon) and sin(m * lon).
    let mut cosm = [0.0f64; MAX_DEG + 1];
    let mut sinm = [0.0f64; MAX_DEG + 1];
    cosm[0] = 1.0;
    sinm[0] = 0.0;
    let (sl, cl) = lon.sin_cos();
    for m in 1..=MAX_DEG {
        cosm[m] = cosm[m - 1] * cl - sinm[m - 1] * sl;
        sinm[m] = sinm[m - 1] * cl + cosm[m - 1] * sl;
    }

    // Spherical harmonic synthesis in geocentric frame (nT).
    let ratio = RE / r;
    let mut r_pow = ratio * ratio; // (RE/r)^(n+2), starting at n = 1 -> (RE/r)^3
    let mut x_gc = 0.0f64;
    let mut y_gc = 0.0f64;
    let mut z_gc = 0.0f64;
    let safe_cos = if c_gc.abs() < 1e-10 { 1e-10_f64.copysign(c_gc) } else { c_gc };
    for n in 1..=MAX_DEG {
        r_pow *= ratio;
        let np1 = (n + 1) as f64;
        for m in 0..=n {
            let gnm = c.g[n][m] + dt * c.dg[n][m];
            let hnm = c.h[n][m] + dt * c.dh[n][m];
            let gc_hc = gnm * cosm[m] + hnm * sinm[m];
            let gs_hc = gnm * sinm[m] - hnm * cosm[m];
            // North (-dV/dphi_gc), East (-dV/dlon / cos(phi_gc)), Down (+dV/dr).
            x_gc -= r_pow * gc_hc * dp[n][m];
            y_gc += r_pow * (m as f64) * gs_hc * p[n][m];
            z_gc -= np1 * r_pow * gc_hc * p[n][m];
        }
    }
    y_gc /= safe_cos;

    // Rotate from geocentric to geodetic NED by psi = phi_gc - phi_gd.
    let cos_psi = c_gc * c_gd + s_gc * s_gd;
    let sin_psi = s_gc * c_gd - c_gc * s_gd;
    let x_gd = x_gc * cos_psi - z_gc * sin_psi;
    let y_gd = y_gc;
    let z_gd = x_gc * sin_psi + z_gc * cos_psi;

    // Convert nT -> milligauss (1 mG = 100 nT).
    let ned_mg = [x_gd * 0.01, y_gd * 0.01, z_gd * 0.01];
    let h_mg = ned_mg[0].hypot(ned_mg[1]);
    let norm_mg = h_mg.hypot(ned_mg[2]);
    let decl_deg = ned_mg[1].atan2(ned_mg[0]).to_degrees();
    let incl_deg = ned_mg[2].atan2(h_mg).to_degrees();
    WmmField { ned_mg, norm_mg, decl_deg, incl_deg }
}

/// Where a log was flown, for the expected Earth field: home (`ORGN` / `HOME_POSITION`)
/// as the ArduPilot WebTools use, else the first point of the position track, else
/// `AHRS_ORIGIN_*`. `(lat_deg, lon_deg, alt_m)`.
pub fn log_location(log: &logcore::Log) -> Option<(f64, f64, f64)> {
    let track = crate::util::Track::from_log(log);
    let first = (0..track.lat.len()).find(|&i| {
        let (la, lo) = (track.lat[i], track.lon[i]);
        la.is_finite() && lo.is_finite() && (la != 0.0 || lo != 0.0) && la.abs() <= 90.0 && lo.abs() <= 180.0
    });
    let alt = first.and_then(|i| track.alt.get(i).copied()).filter(|a| a.is_finite()).unwrap_or(0.0);
    if let Some((la, lo)) = log.home_at(f64::INFINITY) {
        return Some((la, lo, alt));
    }
    if let Some(i) = first {
        return Some((track.lat[i], track.lon[i], alt));
    }
    let la = log.params.get("AHRS_ORIGIN_LAT")?.value;
    let lo = log.params.get("AHRS_ORIGIN_LON")?.value;
    let al = log.params.get("AHRS_ORIGIN_ALT").map_or(0.0, |p| p.value);
    (la != 0.0 || lo != 0.0).then_some((la, lo, al))
}

/// The expected WMM2025 field where and when `log` was flown, with the location used.
pub fn field_from_log(log: &logcore::Log) -> Option<(WmmField, (f64, f64))> {
    let (lat, lon, alt_m) = log_location(log)?;
    let decimal_year = log.utc_start.map_or(2025.5, |ts| 1970.0 + ts as f64 / 31_557_600.0);
    Some((field_ned(lat, lon, alt_m, decimal_year), (lat, lon)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_noaa_wmm2025_test_values() {
        // (decimal_year, alt_km, lat_deg, lon_deg, decl, incl, x_nT, y_nT, z_nT, f_nT)
        type Case = (f64, f64, f64, f64, f64, f64, f64, f64, f64, f64);
        let cases: [Case; 4] = [
            (2025.0, 65.0, 43.0, 93.0, 0.50, 64.10, 24_299.85, 210.52, 50_037.92, 55_626.62),
            (2025.0, 51.0, -33.0, 109.0, -5.49, -67.50, 21_737.78, -2_090.27, -52_710.00, 57_054.75),
            (2025.5, 69.0, 38.0, -144.0, 12.93, 56.97, 22_510.80, 5_167.64, 35_525.99, 42_373.77),
            (2025.5, 22.0, -37.0, 140.0, 9.28, -68.62, 21_404.76, 3_498.90, -55_397.59, 59_492.01),
        ];
        for (yr, alt_km, lat, lon, decl, incl, x_nt, y_nt, z_nt, f_nt) in cases {
            let f = field_ned(lat, lon, alt_km * 1000.0, yr);
            assert!((f.ned_mg[0] - x_nt * 0.01).abs() < 0.02, "X ({lat},{lon}): {} vs {}", f.ned_mg[0], x_nt * 0.01);
            assert!((f.ned_mg[1] - y_nt * 0.01).abs() < 0.02, "Y ({lat},{lon}): {} vs {}", f.ned_mg[1], y_nt * 0.01);
            assert!((f.ned_mg[2] - z_nt * 0.01).abs() < 0.02, "Z ({lat},{lon}): {} vs {}", f.ned_mg[2], z_nt * 0.01);
            assert!((f.norm_mg - f_nt * 0.01).abs() < 0.02, "F ({lat},{lon}): {} vs {}", f.norm_mg, f_nt * 0.01);
            assert!((f.decl_deg - decl).abs() < 0.02, "D ({lat},{lon}): {} vs {decl}", f.decl_deg);
            assert!((f.incl_deg - incl).abs() < 0.02, "I ({lat},{lon}): {} vs {incl}", f.incl_deg);
        }
    }
}
