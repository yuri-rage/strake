//! Units for the numbers strake works out and shows itself: HUD, Info, map and 3D view
//! labels, Log finder. Log fields are shown as logged (plots, Rows, exports): convert one
//! with `feet()`, `knots()`, `kmh()` or `mph()` in its expression. Analysis always works in
//! the log's own units.

/// Altitude and distance.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Length {
    /// m, and km for long distances.
    #[default]
    Meters,
    /// ft, and mi for long distances.
    Feet,
    /// ft, and nautical miles for long distances (aviation).
    FeetNm,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Speed {
    #[default]
    Mps,
    Kmh,
    Knots,
    Mph,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Units {
    pub length: Length,
    pub speed: Speed,
}

const FT: f64 = 0.3048;
const MI: f64 = 1609.344;
const NM: f64 = 1852.0;

impl Length {
    pub const ALL: [Length; 3] = [Length::Meters, Length::Feet, Length::FeetNm];

    pub fn label(self) -> &'static str {
        match self {
            Length::Meters => "Meters (m, km)",
            Length::Feet => "Feet (ft, mi)",
            Length::FeetNm => "Feet (ft, nm)",
        }
    }

    pub fn is_feet(self) -> bool {
        self != Length::Meters
    }
}

impl Speed {
    pub const ALL: [Speed; 4] = [Speed::Mps, Speed::Kmh, Speed::Knots, Speed::Mph];

    /// The unit's symbol.
    pub fn symbol(self) -> &'static str {
        match self {
            Speed::Mps => "m/s",
            Speed::Kmh => "km/h",
            Speed::Knots => "kt",
            Speed::Mph => "mph",
        }
    }

    /// From m/s; the factors are the expression functions' (MAVExplorer's for km/h and knots).
    fn convert(self, v: f64) -> f64 {
        match self {
            Speed::Mps => v,
            Speed::Kmh => v * 3.6,
            Speed::Knots => v / 0.51444,
            Speed::Mph => v / 0.44704,
        }
    }
}

impl Units {
    /// Named choices for Preferences.
    pub const PRESETS: [(&'static str, Units); 3] = [
        ("Metric", Units { length: Length::Meters, speed: Speed::Mps }),
        ("Imperial", Units { length: Length::Feet, speed: Speed::Mph }),
        ("Aviation", Units { length: Length::FeetNm, speed: Speed::Knots }),
    ];

    /// An altitude or height in meters, in the length unit.
    pub fn alt(&self, m: f64) -> f64 {
        if self.length.is_feet() {
            m / FT
        } else {
            m
        }
    }

    /// The altitude unit's symbol.
    pub fn alt_unit(&self) -> &'static str {
        if self.length.is_feet() {
            "ft"
        } else {
            "m"
        }
    }

    /// `123.4 m` or `404.9 ft`.
    pub fn fmt_alt(&self, m: f64, decimals: usize) -> String {
        format!("{:.decimals$} {}", self.alt(m), self.alt_unit())
    }

    /// A distance: `850 m` or `1.25 km`; `2789 ft` or `1.25 mi`; `2789 ft` or `1.25 nm`.
    pub fn fmt_dist(&self, m: f64) -> String {
        match self.length {
            Length::Meters if m.abs() >= 1000.0 => format!("{:.2} km", m / 1000.0),
            Length::Meters => format!("{m:.0} m"),
            Length::Feet if m.abs() >= MI => format!("{:.2} mi", m / MI),
            Length::FeetNm if m.abs() >= NM => format!("{:.2} nm", m / NM),
            Length::Feet | Length::FeetNm => format!("{:.0} ft", m / FT),
        }
    }

    /// The unit for a distance axis `span` meters long: its length in meters, and its symbol.
    pub fn dist_axis(&self, span: f64) -> (f64, &'static str) {
        match self.length {
            Length::Meters if span >= 2000.0 => (1000.0, "km"),
            Length::Meters => (1.0, "m"),
            Length::Feet if span >= 2.0 * MI => (MI, "mi"),
            Length::FeetNm if span >= 2.0 * NM => (NM, "nm"),
            Length::Feet | Length::FeetNm => (FT, "ft"),
        }
    }

    /// A speed in m/s, in the speed unit.
    pub fn speed(&self, mps: f64) -> f64 {
        self.speed.convert(mps)
    }

    pub fn speed_unit(&self) -> &'static str {
        self.speed.symbol()
    }

    /// `12.3 m/s`, `23.9 kt`.
    pub fn fmt_speed(&self, mps: f64, decimals: usize) -> String {
        format!("{:.decimals$} {}", self.speed(mps), self.speed_unit())
    }

    /// A climb rate in m/s: m/s with meters, ft/min with feet (as aviation gives it).
    pub fn climb(&self, mps: f64) -> f64 {
        if self.length.is_feet() {
            mps / FT * 60.0
        } else {
            mps
        }
    }

    pub fn climb_unit(&self) -> &'static str {
        if self.length.is_feet() {
            "ft/min"
        } else {
            "m/s"
        }
    }

    /// `+1.2 m/s`, `+236 ft/min`.
    pub fn fmt_climb(&self, mps: f64) -> String {
        if self.length.is_feet() {
            format!("{:+.0} ft/min", self.climb(mps))
        } else {
            format!("{:+.1} m/s", self.climb(mps))
        }
    }
}

/// The unit a conversion function gives a single field, for its axis label: `feet(GPS.Alt)`
/// is in ft.
pub fn of_conversion(func: &str) -> Option<&'static str> {
    Some(match func {
        "feet" => "ft",
        "knots" => "kt",
        "kmh" => "km/h",
        "mph" => "mph",
        "fahrenheit" => "°F",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_and_formats() {
        let m = Units::default();
        assert_eq!(m.fmt_alt(123.45, 1), "123.5 m");
        assert_eq!(m.fmt_dist(850.0), "850 m");
        assert_eq!(m.fmt_dist(1250.0), "1.25 km");
        assert_eq!(m.fmt_speed(10.0, 1), "10.0 m/s");
        assert_eq!(m.fmt_climb(1.23), "+1.2 m/s");

        let av = Units::PRESETS[2].1;
        assert_eq!(av.fmt_alt(100.0, 0), "328 ft");
        assert_eq!(av.fmt_dist(1000.0), "3281 ft");
        assert_eq!(av.fmt_dist(2.0 * NM), "2.00 nm");
        assert_eq!(av.fmt_speed(10.0, 1), "19.4 kt");
        assert_eq!(av.fmt_climb(1.0), "+197 ft/min");

        let imp = Units::PRESETS[1].1;
        assert_eq!(imp.fmt_speed(10.0, 1), "22.4 mph");
        assert_eq!(imp.fmt_dist(2.0 * MI), "2.00 mi");
        assert_eq!(imp.fmt_alt(100.0, 0), "328 ft");
        assert_eq!(Units { speed: Speed::Kmh, ..m }.fmt_speed(10.0, 0), "36 km/h");
    }
}
