//! Camera events: where and when each photo was taken, from DataFlash `CAM` (the camera's
//! feedback that it took a picture) and `TRIG` (the autopilot triggering it), or a
//! telemetry log's `CAMERA_FEEDBACK`.

use logcore::{Log, MsgTable};

#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    /// Log time, seconds.
    pub t: f64,
    pub lat: f64,
    pub lon: f64,
    /// Altitude above sea level, and above home, in meters (NaN if not logged).
    pub alt: f64,
    pub rel_alt: f64,
    /// Image number, if logged.
    pub img: Option<i64>,
    /// Roll, pitch, yaw in degrees, if logged.
    pub att: Option<[f64; 3]>,
    /// The message it came from: `CAM`, `TRIG`, `CAMERA_FEEDBACK` (with any instance).
    pub source: String,
}

impl Shot {
    /// One line about it in meters, for a KML description (exports don't follow the
    /// display units).
    pub fn describe(&self) -> String {
        self.describe_in(&crate::units::Units::default())
    }

    /// One line about it, for a tooltip, with altitudes in `units`.
    pub fn describe_in(&self, units: &crate::units::Units) -> String {
        let mut s = format!("{}{}", self.source, self.img.map_or(String::new(), |i| format!(" image {i}")));
        if self.alt.is_finite() {
            s.push_str(&format!(" · {}", units.fmt_alt(self.alt, 1)));
        }
        if self.rel_alt.is_finite() {
            s.push_str(&format!(" ({} above home)", units.fmt_alt(self.rel_alt, 1)));
        }
        if let Some([r, p, y]) = self.att {
            s.push_str(&format!(" · roll {r:.1}° pitch {p:.1}° yaw {y:.1}°"));
        }
        s
    }
}

/// Every camera event with a position, in time order.
pub fn shots(log: &Log) -> Vec<Shot> {
    let mut out = Vec::new();
    for t in log.messages.values() {
        match t.base.as_str() {
            "CAM" | "TRIG" => from_table(t, ["Lat", "Lng", "Alt", "RelAlt", "Img"], 1.0, &mut out),
            "CAMERA_FEEDBACK" => from_table(t, ["lat", "lng", "alt_msl", "alt_rel", "img_idx"], 1e-7, &mut out),
            _ => {}
        }
    }
    out.sort_by(|a, b| a.t.total_cmp(&b.t));
    out
}

fn from_table(t: &MsgTable, [lat, lon, alt, rel, img]: [&str; 5], deg: f64, out: &mut Vec<Shot>) {
    let (Some(la), Some(lo)) = (t.num(lat), t.num(lon)) else { return };
    let col = |n: &str| t.num(n);
    let (alt, rel, img) = (col(alt), col(rel), col(img));
    // Both namings: R, P, Y (4.0 and later) and Roll, Pitch, Yaw (older, and MAVLink).
    let att = [("R", "P", "Y"), ("Roll", "Pitch", "Yaw"), ("roll", "pitch", "yaw")]
        .iter()
        .find_map(|(r, p, y)| Some((col(r)?, col(p)?, col(y)?)));
    for i in 0..t.len().min(la.len()).min(lo.len()) {
        let (a, b) = (la[i] * deg, lo[i] * deg);
        // Unset (no fix when taken) or not a position.
        if (a == 0.0 && b == 0.0) || !(a.abs() <= 90.0 && b.abs() <= 180.0) || !t.time[i].is_finite() {
            continue;
        }
        let at = |c: Option<&[f64]>| c.as_ref().and_then(|c| c.get(i)).copied().unwrap_or(f64::NAN);
        out.push(Shot {
            t: t.time[i],
            lat: a,
            lon: b,
            alt: at(alt.as_deref()),
            rel_alt: at(rel.as_deref()),
            img: img.as_ref().and_then(|c| c.get(i)).filter(|v| v.is_finite()).map(|v| *v as i64),
            att: att
                .as_ref()
                .and_then(|(r, p, y)| Some([*r.get(i)?, *p.get(i)?, *y.get(i)?]))
                .filter(|a| a.iter().all(|v| v.is_finite())),
            source: t.name.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta, LogFormat};

    fn table(name: &str, fields: &[(&str, Vec<f64>)], time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: fields.iter().map(|(n, _)| FieldMeta { name: n.to_string(), ..Default::default() }).collect(),
            columns: fields.iter().map(|(_, v)| Column::Num(v.clone())).collect(),
            time,
        }
    }

    #[test]
    fn dataflash_and_mavlink_events_in_time_order() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "CAM".into(),
            table(
                "CAM",
                &[
                    ("Img", vec![1.0, 2.0, 3.0]),
                    ("Lat", vec![33.0, 0.0, 33.1]),
                    ("Lng", vec![-96.0, 0.0, -96.1]),
                    ("Alt", vec![200.0, 0.0, 201.0]),
                    ("RelAlt", vec![20.0, 0.0, 21.0]),
                    ("R", vec![1.0, 0.0, 2.0]),
                    ("P", vec![0.0, 0.0, 0.0]),
                    ("Y", vec![90.0, 0.0, 91.0]),
                ],
                vec![10.0, 11.0, 12.0],
            ),
        );
        log.messages.insert(
            "CAMERA_FEEDBACK".into(),
            table(
                "CAMERA_FEEDBACK",
                &[("lat", vec![330_500_000.0]), ("lng", vec![-960_500_000.0]), ("img_idx", vec![7.0])],
                vec![11.5],
            ),
        );
        let s = shots(&log);
        assert_eq!(
            s.iter().map(|s| (s.t, s.img)).collect::<Vec<_>>(),
            [(10.0, Some(1)), (11.5, Some(7)), (12.0, Some(3))]
        );
        assert_eq!(s[0].att, Some([1.0, 0.0, 90.0]));
        assert!((s[1].lat - 33.05).abs() < 1e-9 && s[1].alt.is_nan() && s[1].att.is_none());
        assert_eq!(s[0].describe(), "CAM image 1 · 200.0 m (20.0 m above home) · roll 1.0° pitch 0.0° yaw 90.0°");
    }
}
