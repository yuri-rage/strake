//! MAVExplorer's functions of whole messages, from pymavlink's `mavextra.py`:
//! `expected_mag(GPS, ATT).x`, `distance_home(GPS)`, `mag_heading_df(MAG, ATT)` and others.
//!
//! Each call is written out as an expression over the messages' fields and parsed in its
//! place, so everything that reads an expression's fields (the time base, which presets
//! apply to a log, what to read from it first) sees the fields it uses. A message's fields
//! are named by its kind: DataFlash message names have at most 4 characters (`GPS`, `ATT`,
//! `MAG2`, `XKF2[0]`); longer names are MAVLink messages (`GPS_RAW_INT`, `ATTITUDE`).

use crate::Error;

/// The functions here: name, the call shape for help, and what it gives.
pub(crate) const FUNCTIONS: &[(&str, &str, &str)] = &[
    (
        "expected_mag",
        "expected_mag(GPS, ATT).x",
        "the Earth field (WMM) expected in the body frame at GPS's position and ATT's attitude, in mGauss; .x, .y or .z (also with roll, pitch, yaw adjustments in degrees)",
    ),
    (
        "expected_mag_yaw",
        "expected_mag_yaw(GPS, ATT, MAG).x",
        "as expected_mag, with the yaw the compass MAG gives (mag_yaw) in place of ATT's (roll and pitch adjustments too; a yaw adjustment is ignored, as in pymavlink)",
    ),
    ("expected_earth_field", "expected_earth_field(GPS).x", "the Earth field (WMM) at GPS's position, NED, in mGauss"),
    ("earth_field_error", "earth_field_error(GPS, XKF2).x", "the EKF's Earth field (MN, ME, MD) less the expected one"),
    ("mag_field", "mag_field(MAG)", "strength of a compass's field"),
    ("mag_field_df", "mag_field_df(MAG)", "strength of a compass's field"),
    (
        "mag_heading",
        "mag_heading(MAG, ATT)",
        "heading from a compass, tilt-compensated by ATT, plus COMPASS_DEC (0 if not logged) or a declination given in degrees",
    ),
    ("mag_heading_df", "mag_heading_df(MAG, ATT)", "as mag_heading"),
    ("mag_yaw", "mag_yaw(GPS, ATT, MAG)", "heading from a compass, with the WMM's declination at GPS's position"),
    ("distance_two", "distance_two(GPS, GPS2)", "horizontal distance between two positions, in meters"),
    ("distance_home", "distance_home(GPS)", "horizontal distance from the first fix, in meters"),
    ("distance_from", "distance_from(GPS, lat, lon)", "horizontal distance from a point, in meters"),
    (
        "altitude",
        "altitude(SCALED_PRESSURE)",
        "barometric altitude from GND_ABS_PRESS and GND_TEMP (or BARO1_GND_PRESS and BARO_GND_TEMP; 0 °C if not logged), or a ground pressure in Pa and temperature in °C given",
    ),
    ("gravity", "gravity(IMU)", "length of the acceleration vector"),
    ("earth_accel_df", "earth_accel_df(IMU, ATT).x", "acceleration in the Earth frame (NED)"),
    ("gps_velocity_df", "gps_velocity_df(GPS).x", "GPS velocity: north, east, down"),
    ("sim_body_rates", "sim_body_rates(SIM).x", "the simulator's body rates from its attitude, in radians per second"),
];

/// Whether `name` is one of these functions.
pub(crate) fn is_message_function(name: &str) -> bool {
    FUNCTIONS.iter().any(|f| f.0 == name)
}

/// Whether a message name is a DataFlash one (at most 4 characters before any `[n]`).
fn dataflash(msg: &str) -> bool {
    msg.split('[').next().unwrap_or(msg).len() <= 4
}

/// Latitude and longitude in degrees, and the fix status if the message has one.
fn position(m: &str) -> (String, String, Option<String>) {
    if dataflash(m) {
        let status = m.starts_with("GPS").then(|| format!("{m}.Status"));
        (format!("{m}.Lat"), format!("{m}.Lng"), status)
    } else {
        let status = m.contains("GPS").then(|| format!("{m}.fix_type"));
        (format!("({m}.lat*1e-7)"), format!("({m}.lon*1e-7)"), status)
    }
}

/// Roll, pitch and yaw in radians.
fn attitude(m: &str) -> [String; 3] {
    if dataflash(m) {
        ["Roll", "Pitch", "Yaw"].map(|f| format!("radians({m}.{f})"))
    } else {
        ["roll", "pitch", "yaw"].map(|f| format!("{m}.{f}"))
    }
}

fn mag(m: &str) -> [String; 3] {
    if dataflash(m) {
        ["MagX", "MagY", "MagZ"].map(|f| format!("{m}.{f}"))
    } else {
        ["xmag", "ymag", "zmag"].map(|f| format!("{m}.{f}"))
    }
}

/// Acceleration in m/s² (a MAVLink IMU's is in milli-g).
fn accel(m: &str) -> [String; 3] {
    if dataflash(m) {
        ["AccX", "AccY", "AccZ"].map(|f| format!("{m}.{f}"))
    } else {
        ["xacc", "yacc", "zacc"].map(|f| format!("({m}.{f}*9.81*0.001)"))
    }
}

/// The rotation matrix (rows a, b, c) for Euler angles in radians, as pymavlink's
/// `Matrix3.from_euler`.
fn rotation([r, p, y]: &[String; 3]) -> [[String; 3]; 3] {
    let (cp, sp) = (format!("cos({p})"), format!("sin({p})"));
    let (cr, sr) = (format!("cos({r})"), format!("sin({r})"));
    let (cy, sy) = (format!("cos({y})"), format!("sin({y})"));
    [
        [format!("{cp}*{cy}"), format!("({sr}*{sp}*{cy}-{cr}*{sy})"), format!("({cr}*{sp}*{cy}+{sr}*{sy})")],
        [format!("{cp}*{sy}"), format!("({sr}*{sp}*{sy}+{cr}*{cy})"), format!("({cr}*{sp}*{sy}-{sr}*{cy})")],
        [format!("(-{sp})"), format!("{sr}*{cp}"), format!("{cr}*{cp}")],
    ]
}

/// The expected Earth field at a message's position, NED, mGauss: zero without a 3D fix,
/// as pymavlink.
fn earth_field(gps: &str) -> [String; 3] {
    let (lat, lon, status) = position(gps);
    [0, 1, 2].map(|i| match &status {
        Some(s) => format!("(({s}>=3)*earth_field({lat},{lon},{i}))"),
        None => format!("earth_field({lat},{lon},{i})"),
    })
}

/// `R`ᵀ·`v`, as pymavlink's `rot.transposed() * v`.
fn transposed_times(r: &[[String; 3]; 3], v: &[String; 3]) -> [String; 3] {
    [0, 1, 2].map(|k| format!("({}*{}+{}*{}+{}*{})", r[0][k], v[0], r[1][k], v[1], r[2][k], v[2]))
}

/// `R`·`v`, written with `v` first so that its message (`IMU` in `earth_accel_df(IMU, ATT)`)
/// sets the time base.
fn times(r: &[[String; 3]; 3], v: &[String; 3]) -> [String; 3] {
    [0, 1, 2].map(|k| format!("({}*{}+{}*{}+{}*{})", v[0], r[k][0], v[1], r[k][1], v[2], r[k][2]))
}

/// Heading in degrees, 0..360, from a compass tilt-compensated by an attitude's rotation,
/// plus `declination` (degrees), as pymavlink's `mag_heading`.
fn heading(mag_msg: &str, att: &str, declination: &str) -> String {
    let [mx, my, mz] = mag(mag_msg);
    let r = rotation(&attitude(att));
    let [cx, cy, cz] = &r[2];
    let head_y = format!("({my}*{cz}-{mz}*{cy})");
    let head_x = format!("({mx}*(1-{cx}**2)-{cx}*({my}*{cy}+{mz}*{cz}))");
    format!("wrap_360(degrees(atan2(-{head_y},{head_x}))+{declination})")
}

/// Great-circle distance in meters between points in degrees, as pymavlink (Earth radius
/// 6371 km).
fn haversine(lat1: &str, lon1: &str, lat2: &str, lon2: &str) -> String {
    let a = format!(
        "(sin(0.5*radians({lat2}-{lat1}))**2+sin(0.5*radians({lon2}-{lon1}))**2*cos(radians({lat1}))*cos(radians({lat2})))"
    );
    // max: rounding can take `a` just past 1 for points on opposite sides of the Earth
    format!("(6371000*2*atan2(sqrt({a}),sqrt(max(0,1-{a}))))")
}

/// Whether `s` is a message name (`GPS`, `XKF2[0]`, `GPS_RAW_INT`).
fn is_message(s: &str) -> bool {
    let base = s.split_once('[').map_or(s, |(b, rest)| {
        if rest.strip_suffix(']').is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())) {
            b
        } else {
            ""
        }
    });
    base.starts_with(|c: char| c.is_ascii_uppercase())
        && base.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

/// The expression for `name(args)`, `.member` taken for a function giving a vector; `args`
/// as typed.
pub(crate) fn expand(name: &str, args: &[String], member: Option<&str>) -> Result<String, Error> {
    let shape = FUNCTIONS.iter().find(|f| f.0 == name).map_or(name, |f| f.1);
    // How many leading arguments are messages, and how many more are optional numbers.
    let (msgs, optional) = match name {
        "expected_mag" => (2, 3),
        "expected_mag_yaw" => (3, 3),
        "expected_earth_field"
        | "mag_field"
        | "mag_field_df"
        | "distance_home"
        | "gravity"
        | "gps_velocity_df"
        | "sim_body_rates" => (1, 0),
        "earth_field_error" | "distance_two" | "earth_accel_df" => (2, 0),
        "mag_heading" | "mag_heading_df" => (2, 1),
        "mag_yaw" => (3, 0),
        "distance_from" => (1, 2),
        "altitude" => (1, 2),
        _ => return Err(Error::UnknownFunction(name.to_string())),
    };
    let required = if name == "distance_from" { 3 } else { msgs };
    if args.len() < required || args.len() > msgs + optional {
        return Err(Error::Arity(name.to_string()));
    }
    if let Some(bad) = args[..msgs].iter().find(|a| !is_message(a)) {
        return Err(Error::InvalidArg(format!("{shape}: {bad} is not a message name")));
    }
    let m = |i: usize| args[i].as_str();
    // An optional number, bracketed, or its default.
    let opt = |i: usize, default: &str| args.get(i).map_or(default.to_string(), |a| format!("({a})"));
    let vector: Option<[String; 3]> = match name {
        "expected_mag" | "expected_mag_yaw" => {
            let [r, p, mut y] = attitude(m(1));
            let (r, p) =
                (format!("({r}+radians{})", opt(msgs, "(0)")), format!("({p}+radians{})", opt(msgs + 1, "(0)")));
            if name == "expected_mag" {
                y = format!("({y}+radians{})", opt(msgs + 2, "(0)"));
            } else {
                // pymavlink takes a yaw adjustment here and doesn't use it; so neither does this
                let (lat, lon, _) = position(m(0));
                y = format!("radians({})", heading(m(2), m(1), &format!("declination({lat},{lon})")));
            }
            Some(transposed_times(&rotation(&[r, p, y]), &earth_field(m(0))))
        }
        "expected_earth_field" => Some(earth_field(m(0))),
        "earth_field_error" => {
            let ef = earth_field(m(0));
            Some([0, 1, 2].map(|i| format!("({}.{}-{})", m(1), ["MN", "ME", "MD"][i], ef[i])))
        }
        "earth_accel_df" => Some(times(&rotation(&attitude(m(1))), &accel(m(0)))),
        "gps_velocity_df" => {
            let g = m(0);
            Some([
                format!("({g}.Spd*cos(radians({g}.GCrs)))"),
                format!("({g}.Spd*sin(radians({g}.GCrs)))"),
                format!("{g}.VZ"),
            ])
        }
        "sim_body_rates" => {
            let s = m(0);
            // Yaw isn't unwrapped, as in pymavlink: a step through 0°/360° is a spike.
            let rate = |f: &str| format!("radians(delta({s}.{f},0,{s}.TimeUS))");
            let (rr, pr, yr) = (rate("Roll"), rate("Pitch"), rate("Yaw"));
            let (phi, theta) = (format!("radians({s}.Roll)"), format!("radians({s}.Pitch)"));
            Some([
                format!("({rr}-{yr}*sin({theta}))"),
                format!("(cos({phi})*{pr}+sin({phi})*{yr}*cos({theta}))"),
                format!("(cos({phi})*{yr}*cos({theta})-sin({phi})*{pr})"),
            ])
        }
        _ => None,
    };
    if let Some(v) = vector {
        let Some(member) = member else {
            return Err(Error::InvalidArg(format!("{name}(…) is a vector: add .x, .y or .z")));
        };
        let i = match member {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            _ => return Err(Error::InvalidArg(format!("{name}(…).{member}: use .x, .y or .z"))),
        };
        return Ok(v[i].clone());
    }
    if let Some(member) = member {
        return Err(Error::InvalidArg(format!("{name}(…) is a number: it has no .{member}")));
    }
    Ok(match name {
        "mag_field" | "mag_field_df" => {
            let [x, y, z] = mag(m(0));
            format!("sqrt({x}**2+{y}**2+{z}**2)")
        }
        "gravity" => {
            let [x, y, z] = accel(m(0));
            format!("sqrt({x}**2+{y}**2+{z}**2)")
        }
        "mag_heading" | "mag_heading_df" => heading(m(0), m(1), &opt(2, "degrees(param(\"COMPASS_DEC\",0))")),
        "mag_yaw" => {
            let (lat, lon, _) = position(m(0));
            heading(m(2), m(1), &format!("declination({lat},{lon})"))
        }
        "distance_two" => {
            let ((la1, lo1, _), (la2, lo2, _)) = (position(m(0)), position(m(1)));
            haversine(&la1, &lo1, &la2, &lo2)
        }
        "distance_from" => {
            let (la, lo, _) = position(m(0));
            haversine(&la, &lo, &format!("({})", m(1)), &format!("({})", m(2)))
        }
        "distance_home" => {
            // From the first sample with a 2D fix; 0 without one, as pymavlink (max() takes
            // the 0 over the gap a log with no fix at all gives).
            let (la, lo, status) = position(m(0));
            let fix = status.map_or("1".to_string(), |s| format!("({s}>=2)"));
            let d = haversine(&la, &lo, &format!("first({la},{fix})"), &format!("first({lo},{fix})"));
            format!("max({fix}*{d},0)")
        }
        "altitude" => {
            let p = m(0);
            let pressure = if dataflash(p) { format!("{p}.Press") } else { format!("({p}.press_abs*100)") };
            let ground = opt(1, "param(\"GND_ABS_PRESS\",param(\"BARO1_GND_PRESS\"))");
            let temp = opt(2, "param(\"GND_TEMP\",param(\"BARO_GND_TEMP\",0))");
            format!("(ln({ground}/{pressure})*({temp}+273.15)*29.271267)")
        }
        _ => return Err(Error::UnknownFunction(name.to_string())),
    })
}

#[cfg(test)]
mod tests {
    use crate::{eval_str, parse, Error};
    use logcore::{Column, FieldMeta, Log, LogFormat, MsgTable, Param};

    fn table(name: &str, fields: &[(&str, &[f64])], time: &[f64]) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.split('[').next().unwrap().into(),
            fields: fields.iter().map(|(n, _)| FieldMeta { name: n.to_string(), ..Default::default() }).collect(),
            columns: fields.iter().map(|(_, v)| Column::Num(v.to_vec())).collect(),
            time: time.to_vec(),
            ..Default::default()
        }
    }

    /// A DataFlash log: GPS getting a fix at the second row, level and pointing north.
    fn log() -> Log {
        let mut l = Log::new(LogFormat::DataFlashBin);
        let t = [1.0, 2.0, 3.0];
        let msgs = [
            table(
                "GPS",
                &[
                    ("Status", &[1.0, 3.0, 3.0]),
                    ("Lat", &[40.0, 40.0, 40.001]),
                    ("Lng", &[-105.0, -105.0, -105.0]),
                    ("Spd", &[0.0, 2.0, 2.0]),
                    ("GCrs", &[0.0, 90.0, 90.0]),
                    ("VZ", &[0.0, 0.5, 0.5]),
                ],
                &t,
            ),
            table("ATT", &[("Roll", &[0.0; 3]), ("Pitch", &[0.0; 3]), ("Yaw", &[0.0; 3])], &t),
            table("MAG", &[("MagX", &[3.0, 3.0, 3.0]), ("MagY", &[0.0; 3]), ("MagZ", &[4.0, 4.0, 4.0])], &t),
            table("IMU", &[("AccX", &[0.0; 3]), ("AccY", &[0.0; 3]), ("AccZ", &[-9.8; 3])], &t),
            table("XKF2[0]", &[("MN", &[200.0; 3]), ("ME", &[30.0; 3]), ("MD", &[400.0; 3])], &t),
        ];
        for m in msgs {
            l.messages.insert(m.name.clone(), m);
        }
        l.params.insert(
            "COMPASS_DEC".into(),
            Param { name: "COMPASS_DEC".into(), value: 0.1, default: None, history: vec![] },
        );
        l
    }

    fn v(l: &Log, e: &str) -> Vec<f64> {
        eval_str(l, e).unwrap_or_else(|err| panic!("{e}: {err}")).values
    }

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    /// Written out over the messages' fields, so those are what the expression reads.
    #[test]
    fn calls_read_their_messages_fields() {
        let e = parse("expected_mag(GPS,ATT).x").unwrap();
        let fields = e.fields();
        for f in ["Status", "Lat", "Lng"] {
            assert!(fields.contains(&("GPS".into(), f.into())), "{f} in {fields:?}");
        }
        // (x is the rotation's first column, which roll leaves out)
        assert!(fields.contains(&("ATT".into(), "Pitch".into())));
        // A MAVLink message's fields by their MAVLink names.
        let fields = parse("distance_home(GPS_RAW_INT)").unwrap().fields();
        assert!(fields.contains(&("GPS_RAW_INT".into(), "fix_type".into())));
        assert!(fields.contains(&("GPS_RAW_INT".into(), "lat".into())));
        let fields = parse("mag_field(SCALED_IMU2)").unwrap().fields();
        assert_eq!(fields[0], ("SCALED_IMU2".into(), "xmag".into()));
        // An instance stays on its fields.
        assert!(parse("earth_field_error(GPS,XKF2[1]).z").unwrap().fields().contains(&("XKF2[1]".into(), "MD".into())));
    }

    #[test]
    fn mistakes_are_named() {
        let err = |e: &str| parse(e).unwrap_err();
        assert!(matches!(err("expected_mag(GPS,ATT)"), Error::InvalidArg(m) if m.contains(".x")));
        assert!(matches!(err("expected_mag(GPS,ATT).w"), Error::InvalidArg(_)));
        assert!(matches!(err("mag_field(MAG).x"), Error::InvalidArg(_)));
        assert!(matches!(err("mag_field(MAG.MagX)"), Error::InvalidArg(m) if m.contains("not a message")));
        assert!(matches!(err("distance_two(GPS)"), Error::Arity(_)));
        assert!(matches!(err("sqrt(ATT.Roll).x"), Error::Parse { .. }));
    }

    #[test]
    fn values() {
        let l = log();
        assert_eq!(v(&l, "mag_field_df(MAG)"), [5.0; 3]);
        assert_eq!(v(&l, "gravity(IMU)"), [9.8; 3]);
        // Level, so the Earth-frame acceleration is the body one.
        assert_eq!(v(&l, "earth_accel_df(IMU,ATT).z"), [-9.8; 3]);
        // IMU, the faster message, sets the time base
        assert_eq!(crate::parse("earth_accel_df(IMU,ATT).x").unwrap().fields()[0].0, "IMU");
        let east = v(&l, "gps_velocity_df(GPS).y");
        assert!(close(east[1], 2.0, 1e-12) && close(v(&l, "gps_velocity_df(GPS).x")[1], 0.0, 1e-12));
        assert_eq!(v(&l, "gps_velocity_df(GPS).z"), [0.0, 0.5, 0.5]);
        // Distance from the first 2D fix (row 2), 0 before it: 0.001° of latitude ≈ 111 m.
        let d = v(&l, "distance_home(GPS)");
        assert_eq!(d[..2], [0.0, 0.0]);
        assert!(close(d[2], 111.19, 0.01), "{d:?}");
        assert!(close(v(&l, "distance_from(GPS, 40, -105)")[2], 111.19, 0.01));
        // Heading of a field pointing north (MagX > 0, MagY = 0): 0°, plus COMPASS_DEC in
        // radians as degrees.
        assert!(close(v(&l, "mag_heading_df(MAG,ATT)")[0], 0.1f64.to_degrees(), 1e-9));
        assert!(close(v(&l, "mag_heading_df(MAG,ATT,5)")[0], 5.0, 1e-9));
    }

    /// The Earth field: the WMM's where GPS has a 3D fix, zero before; turned into the body
    /// frame by the attitude (level and pointing north, so the NED field itself).
    #[test]
    fn earth_field() {
        let l = log();
        let wmm = crate::wmm::field_ned(40.0, -105.0, 0.0, 2025.5);
        for (i, axis) in ["x", "y", "z"].into_iter().enumerate() {
            let ef = v(&l, &format!("expected_earth_field(GPS).{axis}"));
            assert_eq!(ef[0], 0.0, "no 3D fix");
            assert!(close(ef[1], wmm.ned_mg[i], 1e-9));
            let body = v(&l, &format!("expected_mag(GPS,ATT).{axis}"));
            assert!(close(body[1], wmm.ned_mg[i], 1e-9));
        }
        // Yawed 90° right, north lies to the body's left (-y).
        assert!(close(v(&l, "expected_mag(GPS,ATT,0,0,90).y")[1], -wmm.ned_mg[0], 1e-9));
        let err = v(&l, "earth_field_error(GPS,XKF2[0]).x");
        assert!(close(err[1], 200.0 - wmm.ned_mg[0], 1e-9));
        assert!(close(v(&l, "declination(GPS.Lat, GPS.Lng)")[0], wmm.decl_deg, 1e-9));
    }

    /// The simulator's body rates: rolling at 10°/s, level, is a roll rate of 10°/s.
    #[test]
    fn sim_body_rates() {
        let mut l = Log::new(LogFormat::DataFlashBin);
        let t = [0.0, 1.0, 2.0];
        let sim = table(
            "SIM",
            &[("TimeUS", &[0.0, 1e6, 2e6]), ("Roll", &[0.0, 10.0, 20.0]), ("Pitch", &[0.0; 3]), ("Yaw", &[0.0; 3])],
            &t,
        );
        l.messages.insert("SIM".into(), sim);
        let p = v(&l, "sim_body_rates(SIM).x");
        assert!(close(p[1], 10f64.to_radians(), 1e-12) && close(p[2], 10f64.to_radians(), 1e-12), "{p:?}");
    }

    #[test]
    fn param_and_first() {
        let l = log();
        assert_eq!(v(&l, "GPS.Status * 0 + param(\"COMPASS_DEC\")"), [0.1; 3]);
        assert_eq!(v(&l, "GPS.Status * 0 + param(\"NOPE\", 7)"), [7.0; 3]);
        assert!(matches!(eval_str(&l, "GPS.Status + param(\"NOPE\")"), Err(Error::InvalidArg(_))));
        assert!(eval_str(&l, "GPS.Status + param(NOPE)").is_err());
        assert_eq!(v(&l, "first(GPS.Lat, GPS.Status >= 3) + GPS.Status * 0"), [40.0; 3]);
        assert!(v(&l, "first(GPS.Lat, GPS.Status > 5)")[0].is_nan());
    }
}
