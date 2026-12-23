//! Where a log was flown, for the expected Earth field of the WMM2025 model (in
//! [`expr::wmm`], which expressions use too).

pub use expr::wmm::{field_ned, WmmField};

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
