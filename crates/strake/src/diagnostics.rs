//! Hardware report (`*_DEVID`, serial ports, servo/motor mapping, sensor orientation/offsets),
//! flight summary metrics, clickable log health checks, and stream bandwidth stats.
//!
//! Pure analysis with no GUI dependency; results are cached in `AppState` per `LogKey`.

use logcore::{Column, EventKind, Log, LogFormat};

#[derive(Clone, Debug)]
pub struct Report {
    pub health: Vec<HealthItem>,
    pub sensors: Vec<SensorInfo>,
    pub serials: Vec<SerialPortInfo>,
    pub servos: Vec<ServoOutputInfo>,
    pub flight: FlightSummary,
    pub streams: Vec<StreamStat>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warn,
    Ok,
}

#[derive(Clone, Debug)]
pub struct HealthItem {
    pub severity: Severity,
    pub category: &'static str,
    pub summary: String,
    pub time: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SensorInfo {
    pub role: &'static str,
    pub param: String,
    pub chip: String,
    pub bus_type: &'static str,
    pub bus: u8,
    pub address: u8,
    pub orientation: String,
    pub offset_m: Option<[f64; 3]>,
    pub raw_id: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerialPortInfo {
    pub port: usize,
    pub protocol: String,
    pub baud: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServoOutputInfo {
    pub channel: usize,
    pub function: String,
    pub min: i32,
    pub trim: i32,
    pub max: i32,
    pub reversed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FlightSummary {
    pub armed_s: f64,
    pub distance_m: f64,
    pub max_alt_m: Option<f64>,
    pub max_speed_ms: Option<f64>,
    pub batt_min_v: Option<f64>,
    pub batt_max_v: Option<f64>,
    pub batt_mah: Option<f64>,
    pub gps_sats: Option<(u32, u32)>,
    pub gps_min_hdop: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct StreamStat {
    pub name: String,
    pub count: usize,
    pub rate_hz: f64,
    pub bytes_per_sec: f64,
    pub pct: f64,
}

/// Every DataFlash message [`health_checks`] and [`flight_summary`] read, plus those the
/// log loader needs for the vehicle, firmware, modes, events and start time. A log parsed
/// with only these (as Log Finder does) gets the same health results as a full parse.
/// Keep in step with the checks: `summary_messages_cover_the_checks` guards it.
pub const SUMMARY_MESSAGES: &[&str] = &[
    // Loader: firmware and vehicle (MSG, VER), parameters, modes, events, errors, arming,
    // and the GPS week/time for the start date.
    // and the GPS week/time for the start date; CMD for the mission event.
    "MSG", "VER", "PARM", "MODE", "EV", "ERR", "ARM", "GPS", "CMD", // Health checks and flight summary.
    "BARO", "BAT", "POS", "IMU", "MAG", "VIBE", "PM", "POWR", "RCIN", "RCOU", "RSSI", "XKF4", "NKF4",
];

pub fn analyze(log: &Log) -> Report {
    Report {
        health: health_checks(log),
        sensors: sensors(log),
        serials: serial_ports(log),
        servos: servo_outputs(log),
        flight: flight_summary(log),
        streams: stream_stats(log),
    }
}

/// Decode an ArduPilot `ROTATION_*` parameter value.
pub fn decode_rotation(v: i32) -> String {
    match v {
        0 => "None",
        1 => "Yaw45",
        2 => "Yaw90",
        3 => "Yaw135",
        4 => "Yaw180",
        5 => "Yaw225",
        6 => "Yaw270",
        7 => "Yaw315",
        8 => "Roll180",
        10 => "Roll180Yaw90",
        12 => "Pitch180",
        14 => "Roll180Yaw270",
        24 => "Pitch90",
        25 => "Pitch270",
        other => return format!("Rot {other}"),
    }
    .into()
}

/// Decode an ArduPilot 24-bit `DEVID` parameter value.
pub fn decode_devid(role: &'static str, param: &str, raw: u32) -> SensorInfo {
    let bus_type = match raw & 0x07 {
        1 => "I2C",
        2 => "SPI",
        3 => "DroneCAN",
        4 => "SITL",
        5 => "MSP",
        6 => "SERIAL",
        _ => "Unknown",
    };
    let bus = ((raw >> 3) & 0x1F) as u8;
    let address = ((raw >> 8) & 0xFF) as u8;
    let devtype = ((raw >> 16) & 0xFF) as u8;
    let chip = if bus_type == "DroneCAN" { format!("DroneCAN (0x{devtype:02X})") } else { decode_chip(role, devtype) };
    SensorInfo {
        role,
        param: param.to_string(),
        chip,
        bus_type,
        bus,
        address,
        orientation: String::new(),
        offset_m: None,
        raw_id: raw,
    }
}

fn decode_chip(role: &str, devtype: u8) -> String {
    let name = match role {
        "Compass" => match devtype {
            0x01 => Some("HMC5883L"),
            0x02 => Some("LSM303D"),
            0x04 => Some("AK8963"),
            0x05 => Some("BMM150"),
            0x06 => Some("LSM9DS1"),
            0x07 => Some("LIS3MDL"),
            0x08 => Some("AK09916"),
            0x09 => Some("IST8310"),
            0x0A => Some("ICM20948"),
            0x0B => Some("MMC3416"),
            0x0D => Some("IST8308"),
            0x0E => Some("QMC5883L"),
            0x10 => Some("RM3100"),
            0x12 => Some("MMC5983"),
            _ => None,
        },
        "IMU" => match devtype {
            0x21 => Some("MPU6000"),
            0x24 => Some("MPU9250"),
            0x2D => Some("ICM20602"),
            0x2E => Some("ICM20689"),
            0x2F => Some("ICM20948"),
            0x30 => Some("ICM42688"),
            0x31 => Some("ICM42605"),
            0x32 => Some("BMI055"),
            0x33 => Some("BMI088"),
            0x34 => Some("BMI270"),
            0x38 => Some("LSM9DS0"),
            0x39 => Some("LSM9DS1"),
            0x3A => Some("L3GD20"),
            _ => None,
        },
        "Baro" => match devtype {
            0x01 => Some("MS5611"),
            0x02 => Some("MS5607"),
            0x03 => Some("BMP280"),
            0x05 => Some("BMP388"),
            0x07 => Some("DPS280"),
            0x08 => Some("DPS310"),
            0x09 => Some("SPL06"),
            0x0A => Some("ICP101XX"),
            0x0B => Some("ICP201XX"),
            0x0C => Some("FBM320"),
            _ => None,
        },
        "Airspeed" => match devtype {
            0x01 => Some("MS4525"),
            0x02 => Some("MS5525"),
            0x03 => Some("SDP3X"),
            0x04 => Some("DLVR"),
            0x05 => Some("ASP5033"),
            _ => None,
        },
        _ => None,
    };
    name.map(str::to_string).unwrap_or_else(|| format!("type 0x{devtype:02X}"))
}

pub fn sensors(log: &Log) -> Vec<SensorInfo> {
    const PARAMS: &[(&str, &str, Option<usize>)] = &[
        ("IMU", "INS_ACC_ID", Some(1)),
        ("IMU", "INS_ACC2_ID", Some(2)),
        ("IMU", "INS_ACC3_ID", Some(3)),
        ("IMU", "INS_GYR_ID", Some(1)),
        ("IMU", "INS_GYR2_ID", Some(2)),
        ("IMU", "INS_GYR3_ID", Some(3)),
        ("Compass", "COMPASS_DEV_ID", Some(1)),
        ("Compass", "COMPASS_DEV_ID2", Some(2)),
        ("Compass", "COMPASS_DEV_ID3", Some(3)),
        ("Compass", "COMPASS_DEV_ID4", None),
        ("Compass", "COMPASS_DEV_ID5", None),
        ("Compass", "COMPASS_DEV_ID6", None),
        ("Compass", "COMPASS_DEV_ID7", None),
        ("Compass", "COMPASS_DEV_ID8", None),
        ("Baro", "BARO1_DEVID", None),
        ("Baro", "BARO2_DEVID", None),
        ("Baro", "BARO3_DEVID", None),
        ("Airspeed", "ARSPD_DEVID", None),
        ("Airspeed", "ARSPD2_DEVID", None),
    ];
    let mut out = Vec::new();
    for &(role, name, idx) in PARAMS {
        if let Some(p) = log.params.get(name) {
            let raw = p.value as u32;
            if raw == 0 {
                continue;
            }
            let mut info = decode_devid(role, name, raw);
            if let Some(i) = idx {
                if role == "Compass" {
                    let sfx = if i == 1 {
                        ""
                    } else {
                        if i == 2 {
                            "2"
                        } else {
                            "3"
                        }
                    };
                    let orient = log.params.get(&format!("COMPASS_ORIENT{sfx}")).map_or(0, |x| x.value as i32);
                    let ext = log.params.get(&format!("COMPASS_EXTERNAL{sfx}")).map_or(0, |x| x.value as i32);
                    let mut s = if orient != 0 { decode_rotation(orient) } else { String::new() };
                    if ext != 0 {
                        if s.is_empty() {
                            s = "external".into();
                        } else {
                            s.push_str(" (ext)");
                        }
                    }
                    info.orientation = s;
                } else if role == "IMU" {
                    let x = log.params.get(&format!("INS_POS{i}_X")).map_or(0.0, |p| p.value);
                    let y = log.params.get(&format!("INS_POS{i}_Y")).map_or(0.0, |p| p.value);
                    let z = log.params.get(&format!("INS_POS{i}_Z")).map_or(0.0, |p| p.value);
                    if x != 0.0 || y != 0.0 || z != 0.0 {
                        info.offset_m = Some([x, y, z]);
                    }
                }
            }
            out.push(info);
        }
    }
    out
}

pub fn serial_ports(log: &Log) -> Vec<SerialPortInfo> {
    let mut out = Vec::new();
    for port in 0..=9 {
        let Some(p) = log.params.get(&format!("SERIAL{port}_PROTOCOL")) else { continue };
        let proto = p.value.round() as i32;
        if proto <= 0 {
            continue;
        }
        let protocol = match proto {
            1 => "MAVLink1".into(),
            2 => "MAVLink2".into(),
            3 => "FrSky D".into(),
            4 => "FrSky SPort".into(),
            5 => "GPS".into(),
            7 => "Alexmos".into(),
            9 => "Rangefinder".into(),
            10 => "FrSky PassThru".into(),
            11 => "Lidar360".into(),
            16 => "ESC Telemetry".into(),
            19 | 23 => "RCIN".into(),
            28 => "Scripting".into(),
            32 => "MSP".into(),
            33 => "DJI FPV".into(),
            36 => "Crossfire".into(),
            42 => "DisplayPort".into(),
            other => format!("Protocol {other}"),
        };
        let baud_val = log.params.get(&format!("SERIAL{port}_BAUD")).map_or(0, |b| b.value.round() as i32);
        let baud = match baud_val {
            0 => "—".into(),
            1 => "1200".into(),
            2 => "2400".into(),
            4 => "4800".into(),
            9 => "9600".into(),
            19 => "19200".into(),
            38 => "38400".into(),
            57 => "57600".into(),
            111 => "111100".into(),
            115 => "115200".into(),
            230 => "230400".into(),
            256 => "256000".into(),
            460 => "460800".into(),
            500 => "500000".into(),
            921 => "921600".into(),
            1500 => "1500000".into(),
            v => format!("{v}"),
        };
        out.push(SerialPortInfo { port, protocol, baud });
    }
    out
}

pub fn servo_outputs(log: &Log) -> Vec<ServoOutputInfo> {
    let mut out = Vec::new();
    for ch in 1..=16 {
        let Some(f) = log.params.get(&format!("SERVO{ch}_FUNCTION")) else { continue };
        let func = f.value.round() as i32;
        if func <= 0 {
            continue;
        }
        let function = match func {
            1 => "RCPassThru".into(),
            4 => "Aileron".into(),
            19 => "Elevator".into(),
            21 => "Rudder".into(),
            26 => "GroundSteering".into(),
            33..=40 => format!("Motor {}", func - 32),
            51..=58 => format!("RCIN{}", func - 50),
            70 => "Throttle".into(),
            73 => "ThrottleLeft".into(),
            74 => "ThrottleRight".into(),
            75 => "TiltMotorsFront".into(),
            77 => "ElevonLeft".into(),
            78 => "ElevonRight".into(),
            79 => "VTailLeft".into(),
            80 => "VTailRight".into(),
            82..=85 => format!("Motor {}", func - 73),
            other => format!("Func {other}"),
        };
        let gi = |s: &str, d: i32| log.params.get(&format!("SERVO{ch}_{s}")).map_or(d, |p| p.value.round() as i32);
        out.push(ServoOutputInfo {
            channel: ch,
            function,
            min: gi("MIN", 1100),
            trim: gi("TRIM", 1500),
            max: gi("MAX", 1900),
            reversed: gi("REVERSED", 0) != 0,
        });
    }
    out
}

pub fn flight_summary(log: &Log) -> FlightSummary {
    let mut fs = FlightSummary::default();

    // Armed duration from Arm / Disarm event pairs.
    let mut arm_start: Option<f64> = None;
    for e in &log.events {
        match e.kind {
            EventKind::Arm => {
                if arm_start.is_none() {
                    arm_start = Some(e.time);
                }
            }
            EventKind::Disarm => {
                if let Some(t0) = arm_start.take() {
                    if e.time > t0 {
                        fs.armed_s += e.time - t0;
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(t0) = arm_start {
        if log.t_max > t0 {
            fs.armed_s += log.t_max - t0;
        }
    }

    // Distance, max groundspeed, satellites, HDOP from GPS.
    let gps = log.messages.get("GPS").or_else(|| log.messages.get("GPS[0]"));
    if let Some(t) = gps {
        if let (Some(lat), Some(lon)) = (t.num("Lat"), t.num("Lng")) {
            let status = t.num("Status");
            let n = lat.len().min(lon.len());
            let mut prev: Option<(f64, f64)> = None;
            for i in 0..n {
                if status.is_some_and(|s| s.get(i).copied().unwrap_or(0.0) < 3.0) {
                    continue;
                }
                let (la, lo) = (lat[i], lon[i]);
                if !(la.is_finite() && lo.is_finite() && (la != 0.0 || lo != 0.0)) {
                    continue;
                }
                if let Some((pla, plo)) = prev {
                    let dn = (la - pla) * 111_320.0;
                    let de = (lo - plo) * 111_320.0 * la.to_radians().cos();
                    let d = (dn * dn + de * de).sqrt();
                    if d < 500.0 {
                        fs.distance_m += d;
                    }
                }
                prev = Some((la, lo));
            }
        }
        if let Some(spd) = t.num("Spd") {
            fs.max_speed_ms = spd.iter().copied().filter(|v| v.is_finite()).reduce(f64::max);
        }
        if let Some(ns) = t.num("NSats") {
            let (mut lo, mut hi) = (u32::MAX, 0u32);
            for &s in ns {
                if s.is_finite() && s >= 0.0 {
                    let u = s.round() as u32;
                    lo = lo.min(u);
                    hi = hi.max(u);
                }
            }
            if lo <= hi {
                fs.gps_sats = Some((lo, hi));
            }
        }
        if let Some(hd) = t.num("HDop") {
            fs.gps_min_hdop = hd.iter().copied().filter(|v| v.is_finite() && *v > 0.0).reduce(f64::min);
        }
    }

    // Max relative altitude from POS.RelHomeAlt or BARO.Alt.
    let alt_col = log
        .messages
        .get("POS")
        .and_then(|t| t.num("RelHomeAlt"))
        .or_else(|| log.messages.get("BARO").and_then(|t| t.num("Alt")));
    if let Some(a) = alt_col {
        fs.max_alt_m = a.iter().copied().filter(|v| v.is_finite()).reduce(f64::max);
    }

    // Battery voltage min/max and mAh used from BAT / BAT[0].
    let bat = log.messages.get("BAT").or_else(|| log.messages.get("BAT[0]"));
    if let Some(t) = bat {
        if let Some(volt) = t.num("Volt") {
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for &v in volt {
                if v.is_finite() && v > 0.5 {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
            if lo.is_finite() {
                fs.batt_min_v = Some(lo);
                fs.batt_max_v = Some(hi);
            }
        }
        if let Some(ct) = t.num("CurrTot") {
            fs.batt_mah = ct.iter().copied().filter(|v| v.is_finite() && *v >= 0.0).reduce(f64::max);
        }
    }

    fs
}

pub fn health_checks(log: &Log) -> Vec<HealthItem> {
    let mut items = Vec::new();

    // 1. Vibration & clipping (`VIBE`).
    let mut max_vibe = 0.0f64;
    let mut max_vibe_t = None;
    let mut clip_total = 0.0f64;
    let mut clip_t = None;
    for t in log.messages.values().filter(|t| t.base == "VIBE") {
        let xs = t.num("VibeX");
        let ys = t.num("VibeY");
        let zs = t.num("VibeZ");
        for col in [xs, ys, zs].into_iter().flatten() {
            for (i, &v) in col.iter().enumerate() {
                if v.is_finite() && v > max_vibe {
                    max_vibe = v;
                    max_vibe_t = t.time.get(i).copied();
                }
            }
        }
        if let Some(clip) = t.num("Clip") {
            let mut prev = 0.0;
            for (i, &c) in clip.iter().enumerate() {
                if c.is_finite() && c > prev {
                    if clip_t.is_none() {
                        clip_t = t.time.get(i).copied();
                    }
                    prev = c;
                }
            }
            if prev > clip_total {
                clip_total = prev;
            }
        }
    }
    if clip_total > 0.0 {
        items.push(HealthItem {
            severity: Severity::Error,
            category: "Clipping",
            summary: format!("IMU clipped ({clip_total:.0} events)"),
            time: clip_t,
        });
    }
    if max_vibe > 60.0 {
        items.push(HealthItem {
            severity: Severity::Error,
            category: "Vibration",
            summary: format!("High vibration peak ({max_vibe:.1} m/s/s)"),
            time: max_vibe_t,
        });
    } else if max_vibe > 30.0 {
        items.push(HealthItem {
            severity: Severity::Warn,
            category: "Vibration",
            summary: format!("Elevated vibration peak ({max_vibe:.1} m/s/s)"),
            time: max_vibe_t,
        });
    }

    // 2. Power / Vcc & brownout/reset flags (`POWR.Vcc`, `POWR.RFlags`, or `POWER_STATUS.Vcc`).
    let powr = log.messages.get("POWR").or_else(|| log.messages.get("POWER_STATUS"));
    if let Some(t) = powr {
        if let Some(vcc) = t.num("Vcc") {
            let (mut min_v, mut max_v, mut min_t) = (f64::INFINITY, f64::NEG_INFINITY, None);
            for (i, &raw) in vcc.iter().enumerate() {
                if !raw.is_finite() || raw <= 0.0 {
                    continue;
                }
                let v = if raw > 50.0 { raw * 0.001 } else { raw };
                if v < min_v {
                    min_v = v;
                    min_t = t.time.get(i).copied();
                }
                if v > max_v {
                    max_v = v;
                }
            }
            if min_v.is_finite() {
                if min_v < 4.5 {
                    items.push(HealthItem {
                        severity: Severity::Error,
                        category: "Power",
                        summary: format!("Low Vcc ({min_v:.2} V min, {:.2} V spread)", max_v - min_v),
                        time: min_t,
                    });
                } else if min_v < 4.75 || (max_v - min_v) > 0.35 {
                    items.push(HealthItem {
                        severity: Severity::Warn,
                        category: "Power",
                        summary: format!("Vcc sag ({min_v:.2} V min, {:.2} V spread)", max_v - min_v),
                        time: min_t,
                    });
                }
            }
        }
        if let Some(rflags) = t.num("RFlags") {
            for (i, &f) in rflags.iter().enumerate() {
                if f.is_finite() && (f as u32) & 0x01 != 0 {
                    items.push(HealthItem {
                        severity: Severity::Warn,
                        category: "Power",
                        summary: "Board reported brownout/reset flag (POWR.RFlags)".into(),
                        time: t.time.get(i).copied(),
                    });
                    break;
                }
            }
        }
    }

    // 3. EKF variance (`XKF4`, `NKF4`, `EKF_STATUS_REPORT`).
    let mut max_var = 0.0f64;
    let mut max_var_t = None;
    let mut max_var_field = "";
    for t in log.messages.values().filter(|t| matches!(t.base.as_str(), "XKF4" | "NKF4" | "EKF_STATUS_REPORT")) {
        let fields: &[(&str, &str)] = &[
            ("SV", "velocity"),
            ("SP", "position"),
            ("SH", "height"),
            ("SM", "compass"),
            ("velocity_variance", "velocity"),
            ("pos_horiz_variance", "pos horiz"),
            ("pos_vert_variance", "pos vert"),
            ("compass_variance", "compass"),
        ];
        for &(col_name, label) in fields {
            if let Some(col) = t.num(col_name) {
                for (i, &v) in col.iter().enumerate() {
                    if v.is_finite() && v > max_var {
                        max_var = v;
                        max_var_t = t.time.get(i).copied();
                        max_var_field = label;
                    }
                }
            }
        }
    }
    if max_var >= 1.0 {
        items.push(HealthItem {
            severity: Severity::Error,
            category: "EKF",
            summary: format!("High {max_var_field} variance ({max_var:.2})"),
            time: max_var_t,
        });
    } else if max_var >= 0.8 {
        items.push(HealthItem {
            severity: Severity::Warn,
            category: "EKF",
            summary: format!("Elevated {max_var_field} variance ({max_var:.2})"),
            time: max_var_t,
        });
    }

    // 4. Loop performance (`PM.NLon`, `PM.MaxT`).
    if let Some(t) = log.messages.get("PM") {
        if let (Some(nlon), Some(maxt)) = (t.num("NLon"), t.num("MaxT")) {
            let n = nlon.len().min(maxt.len()).min(t.time.len());
            let (mut worst_t, mut worst_us, mut has_long) = (None, 0.0f64, false);
            for i in 0..n {
                if nlon[i].is_finite() && nlon[i] > 0.0 && maxt[i].is_finite() && maxt[i] > worst_us {
                    has_long = true;
                    worst_us = maxt[i];
                    worst_t = Some(t.time[i]);
                }
            }
            if has_long && worst_us > 50_000.0 {
                items.push(HealthItem {
                    severity: Severity::Error,
                    category: "Loop",
                    summary: format!("Long loop ({:.1} ms max)", worst_us * 1e-3),
                    time: worst_t,
                });
            } else if has_long && worst_us > 20_000.0 {
                items.push(HealthItem {
                    severity: Severity::Warn,
                    category: "Loop",
                    summary: format!("Slow loop ({:.1} ms max)", worst_us * 1e-3),
                    time: worst_t,
                });
            }
        }
    }

    // 5. IMU temperature.
    let imu = log.messages.get("IMU").or_else(|| log.messages.get("IMU[0]"));
    if let Some(t) = imu {
        if let Some(temp) = t.num("T") {
            let (mut max_t, mut at_t) = (f64::NEG_INFINITY, None);
            for (i, &c) in temp.iter().enumerate() {
                if c.is_finite() && c > max_t {
                    max_t = c;
                    at_t = t.time.get(i).copied();
                }
            }
            if max_t >= 85.0 {
                items.push(HealthItem {
                    severity: Severity::Error,
                    category: "IMU Temp",
                    summary: format!("High IMU temperature ({max_t:.1} °C)"),
                    time: at_t,
                });
            } else if max_t >= 75.0 {
                items.push(HealthItem {
                    severity: Severity::Warn,
                    category: "IMU Temp",
                    summary: format!("Warm IMU temperature ({max_t:.1} °C)"),
                    time: at_t,
                });
            }
        }
    }

    // 6. Hover throttle headroom (`MOT_THST_HOVER`).
    if let Some(p) = log.params.get("MOT_THST_HOVER") {
        if p.value > 0.70 {
            items.push(HealthItem {
                severity: Severity::Warn,
                category: "Thrust",
                summary: format!("High hover throttle ({:.0}%)", p.value * 100.0),
                time: None,
            });
        }
    }

    // 7. GPS 3D fix loss.
    let gps =
        log.messages.get("GPS").or_else(|| log.messages.get("GPS[0]")).or_else(|| log.messages.get("GPS_RAW_INT"));
    if let Some(t) = gps {
        if let Some(st) = t.num("Status").or_else(|| t.num("fix_type")) {
            let mut had_3d = false;
            for (i, &s) in st.iter().enumerate() {
                if !s.is_finite() {
                    continue;
                }
                if s >= 3.0 {
                    had_3d = true;
                } else if had_3d {
                    items.push(HealthItem {
                        severity: Severity::Warn,
                        category: "GPS",
                        summary: format!("Lost 3D fix (status {s:.0})"),
                        time: t.time.get(i).copied(),
                    });
                    break;
                }
            }
        }
    }

    // 8. Firmware error events.
    let errs: Vec<_> = log.events.iter().filter(|e| e.kind == EventKind::Error).collect();
    if let Some(first) = errs.first() {
        let extra = if errs.len() > 1 { format!(" (+{} more)", errs.len() - 1) } else { String::new() };
        items.push(HealthItem {
            severity: Severity::Error,
            category: "Error",
            summary: format!("{}{extra}", first.desc),
            time: Some(first.time),
        });
    }

    let armed = crate::pid_review::armed_spans(log);
    let in_armed_or_all = |t: f64| armed.is_empty() || armed.iter().any(|&(a, b)| t >= a && t <= b);
    let in_armed_only = |t: f64| !armed.is_empty() && armed.iter().any(|&(a, b)| t >= a && t <= b);

    // 9. Compass field & offsets (`MAG`, `COMPASS_OFS*`).
    for t in log.messages.values().filter(|t| t.base == "MAG") {
        let (Some(mx), Some(my), Some(mz)) = (t.num("MagX"), t.num("MagY"), t.num("MagZ")) else {
            continue;
        };
        let n = mx.len().min(my.len()).min(mz.len()).min(t.time.len());
        let mut norms: Vec<(f64, f64)> = Vec::with_capacity(n);
        for i in 0..n {
            let (x, y, z) = (mx[i], my[i], mz[i]);
            if x.is_finite() && y.is_finite() && z.is_finite() {
                norms.push((t.time[i], (x * x + y * y + z * z).sqrt()));
            }
        }
        if norms.len() >= 10 {
            let mean = norms.iter().map(|&(_, v)| v).sum::<f64>() / norms.len() as f64;
            let (mut min_norm, mut max_norm) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut worst_dev, mut worst_t) = (-1.0f64, None);
            for &(ts, v) in &norms {
                min_norm = min_norm.min(v);
                max_norm = max_norm.max(v);
                let dev = (v - mean).abs();
                if dev > worst_dev {
                    worst_dev = dev;
                    worst_t = Some(ts);
                }
            }
            if !(100.0..=1000.0).contains(&mean) {
                items.push(HealthItem {
                    severity: Severity::Error,
                    category: "Compass",
                    summary: format!("Abnormal magnetic field ({mean:.0} mG on {})", t.name),
                    time: worst_t,
                });
            } else if !(220.0..=670.0).contains(&mean) {
                items.push(HealthItem {
                    severity: Severity::Warn,
                    category: "Compass",
                    summary: format!("Unusual magnetic field ({mean:.0} mG on {})", t.name),
                    time: worst_t,
                });
            }
            if mean > 50.0 {
                let spread = (max_norm - min_norm) / mean;
                if spread > 0.35 {
                    items.push(HealthItem {
                        severity: Severity::Warn,
                        category: "Compass",
                        summary: format!("High magnetic interference ({:.0}% spread on {})", spread * 100.0, t.name),
                        time: worst_t,
                    });
                }
            }
        }
    }
    for sfx in ["", "2", "3"] {
        let ox = log.params.get(&format!("COMPASS_OFS{sfx}_X")).map(|p| p.value);
        let oy = log.params.get(&format!("COMPASS_OFS{sfx}_Y")).map(|p| p.value);
        let oz = log.params.get(&format!("COMPASS_OFS{sfx}_Z")).map(|p| p.value);
        if let (Some(x), Some(y), Some(z)) = (ox, oy, oz) {
            let mag = (x * x + y * y + z * z).sqrt();
            if mag > 600.0 {
                items.push(HealthItem {
                    severity: Severity::Warn,
                    category: "Compass",
                    summary: format!("Large compass{sfx} offsets ({mag:.0} mG)"),
                    time: None,
                });
            }
        }
    }

    // 10. EKF lane switches (`PI`) & fault status (`FS`).
    for t in log.messages.values().filter(|t| matches!(t.base.as_str(), "XKF4" | "NKF4")) {
        if let Some(pi) = t.num("PI") {
            let n = pi.len().min(t.time.len());
            let mut prev: Option<i32> = None;
            for (i, &p_val) in pi.iter().enumerate().take(n) {
                if !p_val.is_finite() || !in_armed_or_all(t.time[i]) {
                    continue;
                }
                let cur = p_val.round() as i32;
                if let Some(p) = prev {
                    if cur != p {
                        items.push(HealthItem {
                            severity: Severity::Warn,
                            category: "EKF",
                            summary: format!("EKF switched primary lane ({p} → {cur}) on {}", t.name),
                            time: Some(t.time[i]),
                        });
                        break;
                    }
                }
                prev = Some(cur);
            }
        }
        if let Some(fs) = t.num("FS") {
            let n = fs.len().min(t.time.len());
            for (i, &f_val) in fs.iter().enumerate().take(n) {
                if f_val.is_finite() {
                    let bits = f_val as u32;
                    if bits != 0 {
                        items.push(HealthItem {
                            severity: Severity::Error,
                            category: "EKF",
                            summary: format!("EKF fault status 0x{bits:X} on {}", t.name),
                            time: Some(t.time[i]),
                        });
                        break;
                    }
                }
            }
        }
    }

    // 11. Battery threshold check (`BAT.Volt` vs `BATT_CRT_VOLT` / `BATT_LOW_VOLT`).
    let bat = log.messages.get("BAT").or_else(|| log.messages.get("BAT[0]"));
    if let Some(t) = bat {
        if let Some(volt) = t.num("Volt") {
            let (mut min_v, mut min_t) = (f64::INFINITY, None);
            for (i, &v) in volt.iter().enumerate() {
                if v.is_finite() && v > 0.5 && v < min_v {
                    min_v = v;
                    min_t = t.time.get(i).copied();
                }
            }
            if min_v.is_finite() {
                let crit = log.params.get("BATT_CRT_VOLT").map_or(0.0, |p| p.value);
                let low = log.params.get("BATT_LOW_VOLT").map_or(0.0, |p| p.value);
                if crit > 0.0 && min_v < crit {
                    items.push(HealthItem {
                        severity: Severity::Error,
                        category: "Battery",
                        summary: format!("Battery below critical threshold ({min_v:.2} V < {crit:.2} V)"),
                        time: min_t,
                    });
                } else if low > 0.0 && min_v < low {
                    items.push(HealthItem {
                        severity: Severity::Warn,
                        category: "Battery",
                        summary: format!("Battery below low threshold ({min_v:.2} V < {low:.2} V)"),
                        time: min_t,
                    });
                }
            }
        }
    }

    // 12. RC input dropouts / zeroed channels (while armed) & RSSI.
    if !armed.is_empty() {
        if let Some(t) = log.messages.get("RCIN") {
            let c1 = t.num("C1");
            let c2 = t.num("C2");
            let c3 = t.num("C3");
            let c4 = t.num("C4");
            let mut prev_armed_t: Option<(usize, f64)> = None;
            let mut reported_gap = false;
            let mut reported_zero = false;
            for (span_idx, &(a, b)) in armed.iter().enumerate() {
                let start = t.time.partition_point(|&ts| ts < a);
                let end = t.time.partition_point(|&ts| ts <= b);
                for (i, &ts) in t.time.iter().enumerate().take(end).skip(start) {
                    if !reported_gap {
                        if let Some((ps, pt)) = prev_armed_t {
                            if ps == span_idx && ts - pt > 1.5 {
                                items.push(HealthItem {
                                    severity: Severity::Warn,
                                    category: "RC",
                                    summary: format!("RC input dropout ({:.1} s)", ts - pt),
                                    time: Some(pt),
                                });
                                reported_gap = true;
                            }
                        }
                    }
                    prev_armed_t = Some((span_idx, ts));
                    if !reported_zero {
                        let c3_zero = c3.and_then(|c| c.get(i)).is_some_and(|&v| v.is_finite() && v <= 0.0);
                        let all_zero = matches!(
                            (
                                c1.and_then(|c| c.get(i)),
                                c2.and_then(|c| c.get(i)),
                                c3.and_then(|c| c.get(i)),
                                c4.and_then(|c| c.get(i)),
                            ),
                            (Some(&a1), Some(&a2), Some(&a3), Some(&a4))
                                if a1.is_finite() && a1 <= 0.0
                                    && a2.is_finite() && a2 <= 0.0
                                    && a3.is_finite() && a3 <= 0.0
                                    && a4.is_finite() && a4 <= 0.0
                        );
                        if c3_zero || all_zero {
                            items.push(HealthItem {
                                severity: Severity::Warn,
                                category: "RC",
                                summary: "RC channels zeroed while armed".into(),
                                time: Some(ts),
                            });
                            reported_zero = true;
                        }
                    }
                }
            }
        }
    }
    if let Some(t) = log.messages.get("RSSI") {
        if let Some(rx) = t.num("RXRSSI") {
            let n = rx.len().min(t.time.len());
            let mut max_r = 0.0f64;
            let (mut min_r, mut min_t) = (f64::INFINITY, None);
            for (i, &v) in rx.iter().enumerate().take(n) {
                if !v.is_finite() {
                    continue;
                }
                max_r = max_r.max(v);
                if in_armed_or_all(t.time[i]) && v < min_r {
                    min_r = v;
                    min_t = Some(t.time[i]);
                }
            }
            if max_r > 0.0 && max_r <= 1.0 && min_r.is_finite() && min_r < 0.20 {
                items.push(HealthItem {
                    severity: Severity::Warn,
                    category: "RC",
                    summary: format!("Low RC RSSI ({:.0}%)", min_r * 100.0),
                    time: min_t,
                });
            }
        }
    }

    // 13. Motor saturation (`RCOU.C{ch}` while armed).
    if !armed.is_empty() {
        if let Some(t) = log.messages.get("RCOU") {
            let mot_pwm_max = log.params.get("MOT_PWM_MAX").map_or(0.0, |p| p.value);
            for ch in 1..=16 {
                let Some(f) = log.params.get(&format!("SERVO{ch}_FUNCTION")) else { continue };
                let func = f.value.round() as i32;
                if !matches!(func, 33..=40 | 82..=85) {
                    continue;
                }
                let Some(col) = t.num(&format!("C{ch}")) else { continue };
                let max_pwm = if mot_pwm_max > 0.0 {
                    mot_pwm_max
                } else {
                    log.params.get(&format!("SERVO{ch}_MAX")).map_or(1950.0, |p| p.value)
                };
                let thresh = max_pwm - 15.0;
                let n = col.len().min(t.time.len());
                let mut sat_start: Option<f64> = None;
                let mut first_sat: Option<(f64, f64)> = None;
                for (i, &val) in col.iter().enumerate().take(n) {
                    let ts = t.time[i];
                    if in_armed_only(ts) && val.is_finite() && val >= thresh {
                        let st = *sat_start.get_or_insert(ts);
                        let dur = ts - st;
                        if dur >= 1.0 && first_sat.is_none() {
                            first_sat = Some((st, dur));
                        } else if let Some((fs, fd)) = first_sat {
                            if (st - fs).abs() < 1e-9 && dur > fd {
                                first_sat = Some((fs, dur));
                            }
                        }
                    } else {
                        sat_start = None;
                    }
                }
                if let Some((sat_t, dur)) = first_sat {
                    items.push(HealthItem {
                        severity: Severity::Warn,
                        category: "Motors",
                        summary: format!("Motor output Ch {ch} saturated ({dur:.1} s)"),
                        time: Some(sat_t),
                    });
                }
            }
        }
    }

    items.sort_by_key(|i| i.severity);
    if items.is_empty() {
        items.push(HealthItem {
            severity: Severity::Ok,
            category: "Health",
            summary: "No issues detected".into(),
            time: None,
        });
    }
    items
}

pub fn stream_stats(log: &Log) -> Vec<StreamStat> {
    let duration = log.duration().max(1e-3);
    let header_bytes = match log.format {
        LogFormat::Tlog => 12.0,
        LogFormat::DataFlashBin | LogFormat::DataFlashText => 3.0,
    };
    let mut stats: Vec<StreamStat> = log
        .messages
        .values()
        .filter(|t| !t.is_empty())
        .map(|t| {
            let mut row_bytes = header_bytes;
            for (f, col) in t.fields.iter().zip(&t.columns) {
                row_bytes += match col {
                    Column::Num(_) => match f.kind {
                        'd' | 'q' | 'Q' => 8.0,
                        'h' | 'H' | 'c' | 'C' => 2.0,
                        'b' | 'B' | 'M' => 1.0,
                        _ => 4.0,
                    },
                    Column::Str(v) => {
                        if v.is_empty() {
                            0.0
                        } else {
                            v.iter().map(|s| s.len() as f64).sum::<f64>() / v.len() as f64
                        }
                    }
                    Column::Array { width, .. } => *width as f64 * 2.0,
                };
            }
            let count = t.len();
            let rate_hz = if count > 1 { (count - 1) as f64 / (t.time[count - 1] - t.time[0]).max(1e-6) } else { 0.0 };
            let bytes_per_sec = count as f64 * row_bytes / duration;
            StreamStat { name: t.name.clone(), count, rate_hz, bytes_per_sec, pct: 0.0 }
        })
        .collect();

    let total_bps: f64 = stats.iter().map(|s| s.bytes_per_sec).sum();
    if total_bps > 0.0 {
        for s in &mut stats {
            s.pct = 100.0 * s.bytes_per_sec / total_bps;
        }
    }
    stats.sort_by(|a, b| b.bytes_per_sec.total_cmp(&a.bytes_per_sec));
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Event, FieldMeta, MsgTable, Param};

    fn table(name: &str, fields: &[(&str, char, Vec<f64>)], time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.split('[').next().unwrap_or(name).into(),
            instance: None,
            fields: fields
                .iter()
                .map(|(n, k, _)| FieldMeta { name: (*n).into(), unit: None, mult: None, kind: *k })
                .collect(),
            columns: fields.iter().map(|(_, _, v)| Column::Num(v.clone())).collect(),
            time,
        }
    }

    fn set_param(log: &mut Log, name: &str, value: f64) {
        log.params.insert(name.into(), Param { name: name.into(), value, default: None, history: vec![] });
    }

    #[test]
    fn decodes_common_devids() {
        let imu = decode_devid("IMU", "INS_ACC_ID", 2 | (1 << 3) | (0x21 << 16));
        assert_eq!((imu.bus_type, imu.bus, imu.address, imu.chip.as_str()), ("SPI", 1, 0, "MPU6000"));
        let mag = decode_devid("Compass", "COMPASS_DEV_ID", 1 | (0x1E << 8) | (0x01 << 16));
        assert_eq!((mag.bus_type, mag.bus, mag.address, mag.chip.as_str()), ("I2C", 0, 0x1E, "HMC5883L"));
        let can = decode_devid("Baro", "BARO1_DEVID", 3 | (2 << 3) | (125 << 8) | (0x42 << 16));
        assert_eq!((can.bus_type, can.bus, can.address), ("DroneCAN", 2, 125));
        assert!(can.chip.contains("DroneCAN"));
        let unk = decode_devid("Baro", "BARO2_DEVID", 1 | (0x77 << 8) | (0xFE << 16));
        assert_eq!(unk.chip, "type 0xFE");
    }

    #[test]
    fn decodes_serials_servos_and_orientations() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        set_param(&mut log, "SERIAL1_PROTOCOL", 2.0);
        set_param(&mut log, "SERIAL1_BAUD", 57.0);
        set_param(&mut log, "SERIAL3_PROTOCOL", 5.0);
        set_param(&mut log, "SERIAL3_BAUD", 230.0);
        set_param(&mut log, "SERIAL4_PROTOCOL", 16.0);
        set_param(&mut log, "SERIAL4_BAUD", 115.0);
        set_param(&mut log, "SERIAL5_PROTOCOL", 0.0);
        set_param(&mut log, "SERVO1_FUNCTION", 33.0);
        set_param(&mut log, "SERVO2_FUNCTION", 34.0);
        set_param(&mut log, "SERVO3_FUNCTION", 4.0);
        set_param(&mut log, "SERVO3_REVERSED", 1.0);
        set_param(&mut log, "SERVO4_FUNCTION", 0.0);
        set_param(&mut log, "COMPASS_DEV_ID", (1 | (0x1E << 8) | (0x09 << 16)) as f64);
        set_param(&mut log, "COMPASS_ORIENT", 8.0);
        set_param(&mut log, "COMPASS_EXTERNAL", 1.0);

        let r = analyze(&log);
        assert_eq!(r.serials.len(), 3);
        assert_eq!((r.serials[0].protocol.as_str(), r.serials[0].baud.as_str()), ("MAVLink2", "57600"));
        assert_eq!((r.serials[1].protocol.as_str(), r.serials[1].baud.as_str()), ("GPS", "230400"));
        assert_eq!((r.serials[2].protocol.as_str(), r.serials[2].baud.as_str()), ("ESC Telemetry", "115200"));
        assert_eq!(r.servos.len(), 3);
        assert_eq!(r.servos[0].function, "Motor 1");
        assert_eq!((r.servos[2].function.as_str(), r.servos[2].reversed), ("Aileron", true));
        assert_eq!(r.sensors[0].orientation, "Roll180 (ext)");
    }

    #[test]
    fn detects_health_issues_and_flight_summary() {
        let clean = Log::new(LogFormat::DataFlashBin);
        let h = health_checks(&clean);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].severity, Severity::Ok);

        let mut log = Log::new(LogFormat::DataFlashBin);
        log.t_min = 0.0;
        log.t_max = 100.0;
        log.messages.insert(
            "VIBE".into(),
            table("VIBE", &[("VibeX", 'f', vec![10.0, 65.0]), ("Clip", 'I', vec![0.0, 2.0])], vec![1.0, 5.0]),
        );
        log.messages.insert("POWR".into(), table("POWR", &[("Vcc", 'f', vec![5.0, 4.4])], vec![1.0, 6.0]));
        log.messages.insert("XKF4".into(), table("XKF4", &[("SP", 'f', vec![0.2, 0.9])], vec![1.0, 7.0]));
        log.messages.insert(
            "GPS".into(),
            table(
                "GPS",
                &[
                    ("Status", 'B', vec![3.0, 3.0, 1.0]),
                    ("NSats", 'B', vec![12.0, 16.0, 4.0]),
                    ("HDop", 'f', vec![0.8, 0.6, 2.5]),
                    ("Spd", 'f', vec![5.0, 14.5, 0.0]),
                ],
                vec![1.0, 5.0, 8.0],
            ),
        );
        log.messages.insert(
            "BAT".into(),
            table("BAT", &[("Volt", 'f', vec![25.2, 22.1]), ("CurrTot", 'f', vec![0.0, 1850.0])], vec![0.0, 90.0]),
        );
        log.messages.insert("IMU".into(), table("IMU", &[("T", 'f', vec![45.0, 78.0])], vec![1.0, 50.0]));
        set_param(&mut log, "MOT_THST_HOVER", 0.78);
        log.events.push(Event { time: 2.0, kind: EventKind::Arm, desc: "Armed".into() });
        log.events.push(Event { time: 92.0, kind: EventKind::Disarm, desc: "Disarmed".into() });
        log.events.push(Event { time: 9.0, kind: EventKind::Error, desc: "ERR: Failsafe".into() });
        set_param(&mut log, "INS_ACC_ID", (2 | (0x30 << 16)) as f64);

        let r = analyze(&log);
        assert_eq!(r.sensors[0].chip, "ICM42688");
        assert!((r.flight.armed_s - 90.0).abs() < 1e-6);
        assert_eq!(r.flight.gps_sats, Some((4, 16)));
        assert_eq!(r.flight.batt_mah, Some(1850.0));
        assert!(r.health.iter().any(|i| i.category == "Clipping" && i.severity == Severity::Error));
        assert!(r.health.iter().any(|i| i.category == "Vibration" && i.severity == Severity::Error));
        assert!(r.health.iter().any(|i| i.category == "Power" && i.severity == Severity::Error));
        assert!(r.health.iter().any(|i| i.category == "EKF" && i.severity == Severity::Warn));
        assert!(r.health.iter().any(|i| i.category == "IMU Temp" && i.severity == Severity::Warn));
        assert!(r.health.iter().any(|i| i.category == "Thrust" && i.severity == Severity::Warn));
        assert!(r.health.iter().any(|i| i.category == "GPS" && i.severity == Severity::Warn));
        assert!(r.health.iter().any(|i| i.category == "Error" && i.severity == Severity::Error));
    }

    #[test]
    fn detects_compass_ekf_battery_rc_and_motor_health() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.t_min = 0.0;
        log.t_max = 30.0;
        log.events.push(Event { time: 2.0, kind: EventKind::Arm, desc: "Armed".into() });
        log.events.push(Event { time: 25.0, kind: EventKind::Disarm, desc: "Disarmed".into() });

        // Compass: high interference (400..800 mG) + large offsets.
        let mag_t: Vec<f64> = (0..12).map(|i| 3.0 + i as f64).collect();
        let mag_x: Vec<f64> = (0..12).map(|i| if i == 6 { 800.0 } else { 400.0 }).collect();
        log.messages.insert(
            "MAG".into(),
            table("MAG", &[("MagX", 'f', mag_x), ("MagY", 'f', vec![0.0; 12]), ("MagZ", 'f', vec![0.0; 12])], mag_t),
        );
        set_param(&mut log, "COMPASS_OFS_X", 500.0);
        set_param(&mut log, "COMPASS_OFS_Y", 400.0);
        set_param(&mut log, "COMPASS_OFS_Z", 0.0);

        // EKF: primary lane switch + fault bit.
        log.messages.insert(
            "XKF4".into(),
            table("XKF4", &[("PI", 'B', vec![0.0, 0.0, 1.0]), ("FS", 'H', vec![0.0, 0.0, 4.0])], vec![3.0, 6.0, 10.0]),
        );

        // Battery: drops below BATT_CRT_VOLT.
        set_param(&mut log, "BATT_CRT_VOLT", 21.0);
        set_param(&mut log, "BATT_LOW_VOLT", 22.2);
        log.messages.insert("BAT".into(), table("BAT", &[("Volt", 'f', vec![24.0, 22.0, 20.5])], vec![1.0, 8.0, 14.0]));

        // RC: low normalized RSSI while armed.
        log.messages
            .insert("RSSI".into(), table("RSSI", &[("RXRSSI", 'f', vec![0.85, 0.12, 0.7])], vec![4.0, 12.0, 18.0]));

        // Motors: Ch 1 saturated for > 1.0 s while armed.
        set_param(&mut log, "SERVO1_FUNCTION", 33.0);
        set_param(&mut log, "MOT_PWM_MAX", 1950.0);
        log.messages.insert(
            "RCOU".into(),
            table(
                "RCOU",
                &[("C1", 'H', vec![1500.0, 1945.0, 1950.0, 1940.0, 1500.0])],
                vec![5.0, 15.0, 15.8, 16.5, 18.0],
            ),
        );

        let h = health_checks(&log);
        assert!(h.iter().any(|i| i.category == "Compass"
            && i.severity == Severity::Warn
            && i.summary.contains("interference")
            && i.time == Some(9.0)));
        assert!(h.iter().any(|i| i.category == "Compass"
            && i.severity == Severity::Warn
            && i.summary.contains("offsets")
            && i.time.is_none()));
        assert!(h.iter().any(|i| i.category == "EKF"
            && i.severity == Severity::Warn
            && i.summary.contains("lane")
            && i.time == Some(10.0)));
        assert!(h.iter().any(|i| i.category == "EKF"
            && i.severity == Severity::Error
            && i.summary.contains("fault")
            && i.time == Some(10.0)));
        assert!(h.iter().any(|i| i.category == "Battery"
            && i.severity == Severity::Error
            && i.summary.contains("critical")
            && i.time == Some(14.0)));
        assert!(h.iter().any(|i| i.category == "RC"
            && i.severity == Severity::Warn
            && i.summary.contains("RSSI")
            && i.time == Some(12.0)));
        assert!(h.iter().any(|i| i.category == "Motors"
            && i.severity == Severity::Warn
            && i.summary.contains("Ch 1 saturated")
            && i.time == Some(15.0)));
    }

    #[test]
    fn stream_stats_sorted_and_sum_to_100() {
        let mut log = Log::new(LogFormat::Tlog);
        log.t_min = 0.0;
        log.t_max = 10.0;
        log.messages.insert(
            "ATTITUDE".into(),
            table(
                "ATTITUDE",
                &[("roll", 'f', vec![0.0; 100]), ("pitch", 'f', vec![0.0; 100])],
                (0..100).map(|i| i as f64 * 0.1).collect(),
            ),
        );
        log.messages.insert(
            "HEARTBEAT".into(),
            table("HEARTBEAT", &[("mode", 'B', vec![0.0; 10])], (0..10).map(|i| i as f64).collect()),
        );
        let s = stream_stats(&log);
        assert_eq!(s[0].name, "ATTITUDE");
        assert!(s[0].bytes_per_sec > s[1].bytes_per_sec);
        let pct_sum: f64 = s.iter().map(|x| x.pct).sum();
        assert!((pct_sum - 100.0).abs() < 1e-6, "pct_sum={pct_sum}");
    }

    /// Every DataFlash table the checks read must be in [`SUMMARY_MESSAGES`], or Log
    /// Finder's partial parse would silently skip a check.
    #[test]
    fn summary_messages_cover_the_checks() {
        let src = include_str!("diagnostics.rs");
        let body = &src[src.find("pub fn flight_summary").unwrap()..src.find("pub fn stream_stats").unwrap()];
        let mut missing = Vec::new();
        for pat in ["messages.get(\"", "base == \""] {
            for (i, _) in body.match_indices(pat) {
                let rest = &body[i + pat.len()..];
                let name = &rest[..rest.find('"').unwrap()];
                let name = name.split('[').next().unwrap();
                // MAVLink (.tlog) messages have underscores; DataFlash names don't.
                if name.contains('_') || name.is_empty() {
                    continue;
                }
                if !SUMMARY_MESSAGES.contains(&name) {
                    missing.push(name.to_string());
                }
            }
        }
        assert!(missing.is_empty(), "add to SUMMARY_MESSAGES: {missing:?}");
    }
}
