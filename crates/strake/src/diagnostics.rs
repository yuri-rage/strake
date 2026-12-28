//! Hardware report (`*_DEVID`, serial ports, servo/motor mapping, sensor orientation/offsets),
//! flight summary metrics, clickable log health checks, and stream bandwidth stats.
//!
//! Pure analysis with no GUI dependency; results are cached in `AppState` per `LogKey`.

use logcore::{Column, EventKind, Log, LogFormat, MsgTable};
use std::borrow::Cow;

/// A column, borrowed from the log or rescaled into a copy.
type Series<'a> = Cow<'a, [f64]>;

#[derive(Clone, Debug)]
pub struct Report {
    pub health: Vec<HealthItem>,
    pub sensors: Vec<SensorInfo>,
    pub serials: Vec<SerialPortInfo>,
    pub servos: Vec<ServoOutputInfo>,
    pub flight: FlightSummary,
    pub streams: Vec<StreamStat>,
    /// Files embedded in the log (`FILE` records).
    pub files: Vec<dataflash::EmbeddedFile>,
    /// Watchdog resets, internal errors and main loop stalls the firmware recorded.
    pub faults: crate::faults::Faults,
    /// Loop timing, CPU load, free memory and thread stacks.
    pub system: crate::system::System,
    /// DroneCAN nodes (`CAND`, `CANH`).
    pub can_nodes: Vec<crate::dronecan::Node>,
    /// CAN bus traffic (`CANS`).
    pub can_buses: Vec<crate::dronecan::Bus>,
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
    /// `SERIAL2`, or `CAN_D1_UC_S1` for a port on a DroneCAN node.
    pub port: String,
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
    /// How the output also goes out over DroneCAN ([`crate::dronecan::output_routes`]).
    pub can: Vec<String>,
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
    // the GPS week/time for the start date, and CMD for the mission event.
    "MSG", "VER", "PARM", "MODE", "EV", "ERR", "ARM", "GPS", "CMD", // Health checks and flight summary.
    "BARO", "BAT", "POS", "IMU", "MAG", "VIBE", "PM", "POWR", "RCIN", "RCOU", "RCO2", "RCO3", "RSSI", "XKF4", "NKF4",
    "WDOG", "MON", // Faults (`faults.rs`).
];

pub fn analyze(log: &Log) -> Report {
    let can_nodes = crate::dronecan::nodes(log);
    let mut sensors = sensors(log);
    for s in sensors.iter_mut().filter(|s| s.bus_type == "DroneCAN") {
        if let Some(name) = crate::dronecan::node_name(&can_nodes, s.bus + 1, s.address) {
            s.chip = name.to_string();
        }
    }
    let faults = crate::faults::analyze(log);
    Report {
        health: health_checks_with(log, &faults),
        sensors,
        serials: serial_ports(log),
        servos: servo_outputs(log),
        flight: flight_summary(log),
        streams: stream_stats(log),
        files: dataflash::embedded_files(log),
        faults,
        system: crate::system::analyze(log),
        can_nodes,
        can_buses: crate::dronecan::buses(log),
    }
}

/// Decode an ArduPilot `ROTATION_*` parameter value (`rotations.h`).
pub fn decode_rotation(v: i32) -> String {
    match v {
        0..=43 => crate::magfit::rotation_name(v as u8),
        100 => "Custom (old)".into(),
        101 => "Custom 1".into(),
        102 => "Custom 2".into(),
        other => format!("rotation {other}"),
    }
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
        7 => "WSPI",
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

/// The chip, from a DEVID's device type: the `DevTypes` enums in AP_InertialSensor_Backend.h
/// (accelerometer and gyro ids do not overlap), AP_Compass_Backend.h, AP_Baro_Backend.h and
/// AP_Airspeed_Backend.h.
fn decode_chip(role: &str, devtype: u8) -> String {
    let name = match role {
        "Compass" => match devtype {
            0x01 => Some("HMC5883 (old id)"),
            0x02 => Some("LSM303D"),
            0x04 => Some("AK8963"),
            0x05 => Some("BMM150"),
            0x06 => Some("LSM9DS1"),
            0x07 => Some("HMC5883"),
            0x08 => Some("LIS3MDL"),
            0x09 => Some("AK09916"),
            0x0A => Some("IST8310"),
            0x0B => Some("ICM20948"),
            0x0C => Some("MMC3416"),
            0x0D => Some("QMC5883L"),
            0x0E => Some("MAG3110"),
            0x0F => Some("SITL"),
            0x10 => Some("IST8308"),
            0x11 | 0x12 => Some("RM3100"),
            0x13 => Some("MMC5983"),
            0x14 => Some("AK09918"),
            0x15 => Some("AK09915"),
            0x16 => Some("QMC5883P"),
            0x17 => Some("BMM350"),
            0x18 | 0x19 => Some("IIS2MDC"),
            0x1A => Some("AF9838"),
            0x1B => Some("AK09940A"),
            _ => None,
        },
        "IMU" => match devtype {
            0x09 => Some("BMI160"),
            0x10 => Some("L3G4200D"),
            0x11 => Some("LSM303D"),
            0x12 => Some("BMA180"),
            0x13 | 0x21 => Some("MPU6000"),
            0x16 | 0x24 => Some("MPU9250"),
            0x17 => Some("IIS328DQ"),
            0x18 | 0x26 => Some("LSM9DS1"),
            0x22 => Some("L3GD20"),
            0x25 => Some("I3G4250D"),
            0x27 => Some("ICM20789"),
            0x28 => Some("ICM20689"),
            0x29 => Some("BMI055"),
            0x2A => Some("SITL"),
            0x2B => Some("BMI088"),
            0x2C => Some("ICM20948"),
            0x2D => Some("ICM20648"),
            0x2E => Some("ICM20649"),
            0x2F => Some("ICM20602"),
            0x30 => Some("ICM20601"),
            0x31 => Some("ADIS1647x"),
            0x32 => Some("serial"),
            0x33 => Some("ICM40609"),
            0x34 => Some("ICM42688"),
            0x35 => Some("ICM42605"),
            0x36 => Some("ICM40605"),
            0x37 => Some("IIM42652"),
            0x38 => Some("BMI270"),
            0x39 => Some("BMI085"),
            0x3A => Some("ICM42670"),
            0x3B => Some("ICM45686"),
            0x3C => Some("SCHA63T"),
            0x3D => Some("IIM42653"),
            0x3E => Some("LSM6DSV16X"),
            0x3F => Some("ASM330"),
            0x40 => Some("ADIS16607"),
            0x41 => Some("SCH16T"),
            0x42 => Some("LSM6DSV32X"),
            0x43 => Some("LSM6DSK320X"),
            0x44 => Some("ICM56686"),
            _ => None,
        },
        "Baro" => match devtype {
            0x01 => Some("SITL"),
            0x02 => Some("BMP085"),
            0x03 => Some("BMP280"),
            0x04 => Some("BMP388"),
            0x05 => Some("DPS280"),
            0x06 => Some("DPS310"),
            0x07 => Some("FBM320"),
            0x08 => Some("ICM20789"),
            0x09 => Some("Keller LD"),
            0x0A => Some("LPS2XH"),
            0x0B => Some("MS5611"),
            0x0C => Some("SPL06"),
            0x0D => Some("DroneCAN"),
            0x0E => Some("MSP"),
            0x0F => Some("ICP101XX"),
            0x10 => Some("ICP201XX"),
            0x11 => Some("MS5607"),
            0x12 => Some("MS5837-30BA"),
            0x13 => Some("MS5637"),
            0x14 => Some("BMP390"),
            0x15 => Some("BMP581"),
            0x16 => Some("SPA06"),
            0x17 => Some("AUAV"),
            0x18 => Some("MS5837-02BA"),
            _ => None,
        },
        "Airspeed" => match devtype {
            0x01 => Some("SITL"),
            0x02 => Some("MS4525"),
            0x03 => Some("MS5525"),
            0x04 => Some("DLVR"),
            0x05 => Some("MSP"),
            0x06 => Some("SDP3X"),
            0x07 => Some("DroneCAN"),
            0x08 => Some("analog"),
            0x09 => Some("NMEA"),
            0x0A => Some("ASP5033"),
            0x0B => Some("AUAV"),
            0x0C => Some("scripting"),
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
        ("IMU", "INS4_ACC_ID", Some(4)),
        ("IMU", "INS4_GYR_ID", Some(4)),
        ("IMU", "INS5_ACC_ID", Some(5)),
        ("IMU", "INS5_GYR_ID", Some(5)),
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
                    // 16-character names: COMPASS_EXTERNAL, then COMPASS_EXTERN2 / 3.
                    let ext_name =
                        if sfx.is_empty() { "COMPASS_EXTERNAL".into() } else { format!("COMPASS_EXTERN{sfx}") };
                    let ext = log.params.get(&ext_name).map_or(0, |x| x.value as i32);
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
                    // The fourth and fifth have parameter groups of their own.
                    let pos = if i <= 3 { format!("INS_POS{i}") } else { format!("INS{i}_POS") };
                    let [x, y, z] =
                        ["X", "Y", "Z"].map(|a| log.params.get(&format!("{pos}_{a}")).map_or(0.0, |p| p.value));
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

/// `SERVOn_FUNCTION` values (SRV_Channel.cpp).
const SERVO_FUNCTIONS: &[(i32, &str)] = &[
    (1, "RCPassThru"),
    (2, "Flap"),
    (3, "FlapAuto"),
    (4, "Aileron"),
    (6, "Mount1Yaw"),
    (7, "Mount1Pitch"),
    (8, "Mount1Roll"),
    (9, "Mount1Retract"),
    (10, "CameraTrigger"),
    (12, "Mount2Yaw"),
    (13, "Mount2Pitch"),
    (14, "Mount2Roll"),
    (15, "Mount2Retract"),
    (16, "DifferentialSpoilerLeft1"),
    (17, "DifferentialSpoilerRight1"),
    (19, "Elevator"),
    (21, "Rudder"),
    (22, "SprayerPump"),
    (23, "SprayerSpinner"),
    (24, "FlaperonLeft"),
    (25, "FlaperonRight"),
    (26, "GroundSteering"),
    (27, "Parachute"),
    (28, "Gripper"),
    (29, "LandingGear"),
    (30, "EngineRunEnable"),
    (31, "HeliRSC"),
    (32, "HeliTailRSC"),
    (33, "Motor1"),
    (34, "Motor2"),
    (35, "Motor3"),
    (36, "Motor4"),
    (37, "Motor5"),
    (38, "Motor6"),
    (39, "Motor7"),
    (40, "Motor8"),
    (41, "TiltMotorsFront"),
    (45, "TiltMotorsRear"),
    (46, "TiltMotorRearLeft"),
    (47, "TiltMotorRearRight"),
    (51, "RCIN1"),
    (52, "RCIN2"),
    (53, "RCIN3"),
    (54, "RCIN4"),
    (55, "RCIN5"),
    (56, "RCIN6"),
    (57, "RCIN7"),
    (58, "RCIN8"),
    (59, "RCIN9"),
    (60, "RCIN10"),
    (61, "RCIN11"),
    (62, "RCIN12"),
    (63, "RCIN13"),
    (64, "RCIN14"),
    (65, "RCIN15"),
    (66, "RCIN16"),
    (67, "Ignition"),
    (69, "Starter"),
    (70, "Throttle"),
    (71, "TrackerYaw"),
    (72, "TrackerPitch"),
    (73, "ThrottleLeft"),
    (74, "ThrottleRight"),
    (75, "TiltMotorFrontLeft"),
    (76, "TiltMotorFrontRight"),
    (77, "ElevonLeft"),
    (78, "ElevonRight"),
    (79, "VTailLeft"),
    (80, "VTailRight"),
    (81, "BoostThrottle"),
    (82, "Motor9"),
    (83, "Motor10"),
    (84, "Motor11"),
    (85, "Motor12"),
    (86, "DifferentialSpoilerLeft2"),
    (87, "DifferentialSpoilerRight2"),
    (88, "Winch"),
    (89, "Main Sail"),
    (90, "CameraISO"),
    (91, "CameraAperture"),
    (92, "CameraFocus"),
    (93, "CameraShutterSpeed"),
    (94, "Script1"),
    (95, "Script2"),
    (96, "Script3"),
    (97, "Script4"),
    (98, "Script5"),
    (99, "Script6"),
    (100, "Script7"),
    (101, "Script8"),
    (102, "Script9"),
    (103, "Script10"),
    (104, "Script11"),
    (105, "Script12"),
    (106, "Script13"),
    (107, "Script14"),
    (108, "Script15"),
    (109, "Script16"),
    (110, "Airbrakes"),
    (120, "NeoPixel1"),
    (121, "NeoPixel2"),
    (122, "NeoPixel3"),
    (123, "NeoPixel4"),
    (124, "RateRoll"),
    (125, "RatePitch"),
    (126, "RateThrust"),
    (127, "RateYaw"),
    (128, "WingSailElevator"),
    (129, "ProfiLED1"),
    (130, "ProfiLED2"),
    (131, "ProfiLED3"),
    (132, "ProfiLEDClock"),
    (133, "Winch Clutch"),
    (134, "SERVOn_MIN"),
    (135, "SERVOn_TRIM"),
    (136, "SERVOn_MAX"),
    (137, "SailMastRotation"),
    (138, "Alarm"),
    (139, "Alarm Inverted"),
    (140, "RCIN1Scaled"),
    (141, "RCIN2Scaled"),
    (142, "RCIN3Scaled"),
    (143, "RCIN4Scaled"),
    (144, "RCIN5Scaled"),
    (145, "RCIN6Scaled"),
    (146, "RCIN7Scaled"),
    (147, "RCIN8Scaled"),
    (148, "RCIN9Scaled"),
    (149, "RCIN10Scaled"),
    (150, "RCIN11Scaled"),
    (151, "RCIN12Scaled"),
    (152, "RCIN13Scaled"),
    (153, "RCIN14Scaled"),
    (154, "RCIN15Scaled"),
    (155, "RCIN16Scaled"),
    (156, "LiftRelease"),
    (160, "Motor13"),
    (161, "Motor14"),
    (162, "Motor15"),
    (163, "Motor16"),
    (164, "Motor17"),
    (165, "Motor18"),
    (166, "Motor19"),
    (167, "Motor20"),
    (168, "Motor21"),
    (169, "Motor22"),
    (170, "Motor23"),
    (171, "Motor24"),
    (172, "Motor25"),
    (173, "Motor26"),
    (174, "Motor27"),
    (175, "Motor28"),
    (176, "Motor29"),
    (177, "Motor30"),
    (178, "Motor31"),
    (179, "Motor32"),
    (180, "CameraZoom"),
    (181, "Lights1"),
    (182, "Lights2"),
    (183, "VideoSwitch"),
    (184, "Actuator1"),
    (185, "Actuator2"),
    (186, "Actuator3"),
    (187, "Actuator4"),
    (188, "Actuator5"),
    (189, "Actuator6"),
];
/// `SERIALn_PROTOCOL` values (AP_SerialManager.cpp).
const SERIAL_PROTOCOLS: &[(i32, &str)] = &[
    (1, "MAVLink1"),
    (2, "MAVLink2"),
    (3, "Frsky D"),
    (4, "Frsky SPort"),
    (5, "GPS"),
    (7, "Alexmos Gimbal Serial"),
    (8, "Gimbal"),
    (9, "Rangefinder"),
    (10, "FrSky SPort Passthrough (OpenTX)"),
    (11, "Lidar360"),
    (13, "Beacon"),
    (14, "Volz servo out"),
    (15, "SBus servo out"),
    (16, "ESC Telemetry"),
    (17, "Devo Telemetry"),
    (18, "OpticalFlow"),
    (19, "RobotisServo"),
    (20, "NMEA Output"),
    (21, "WindVane"),
    (22, "SLCAN"),
    (23, "RCIN"),
    (24, "EFI Serial"),
    (25, "LTM"),
    (26, "RunCam"),
    (27, "HottTelem"),
    (28, "Scripting"),
    (29, "Crossfire VTX"),
    (30, "Generator"),
    (31, "Winch"),
    (32, "MSP"),
    (33, "DJI FPV"),
    (34, "AirSpeed"),
    (35, "ADSB"),
    (36, "AHRS"),
    (37, "SmartAudio"),
    (38, "FETtecOneWire"),
    (39, "Torqeedo"),
    (40, "AIS"),
    (41, "CoDevESC"),
    (42, "DisplayPort"),
    (43, "MAVLink High Latency"),
    (44, "IRC Tramp"),
    (45, "DDS XRCE"),
    (46, "IMUDATA"),
    (48, "PPP"),
    (49, "i-BUS Telemetry"),
    (50, "IOMCU"),
];

/// A `SERIALn_PROTOCOL` value's name.
fn protocol_name(proto: i32) -> String {
    SERIAL_PROTOCOLS
        .iter()
        .find(|(k, _)| *k == proto)
        .map_or_else(|| format!("Protocol {proto}"), |(_, n)| n.to_string())
}

/// A `SERIALn_BAUD` value as AP_SerialManager::map_baudrate reads it: a few by number, else
/// thousands, or past 2000 the baud itself.
fn baud_text(baud_val: i32) -> String {
    match baud_val {
        i32::MIN..=0 => "—".into(),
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
        460 => "460800".into(),
        921 => "921600".into(),
        v if v > 2000 => v.to_string(),
        v => format!("{v}000"),
    }
}

pub fn serial_ports(log: &Log) -> Vec<SerialPortInfo> {
    let mut out = Vec::new();
    for port in 0..=9 {
        let Some(p) = log.params.get(&format!("SERIAL{port}_PROTOCOL")) else { continue };
        let proto = p.value.round() as i32;
        if proto <= 0 {
            continue;
        }
        let baud_val = log.params.get(&format!("SERIAL{port}_BAUD")).map_or(0, |b| b.value.round() as i32);
        out.push(SerialPortInfo {
            port: format!("SERIAL{port}"),
            protocol: protocol_name(proto),
            baud: baud_text(baud_val),
        });
    }
    for p in crate::dronecan::serial_ports(log) {
        out.push(SerialPortInfo {
            port: format!("CAN_D{}_UC_S{}", p.driver, p.port),
            protocol: format!("{}, via node {}'s SERIAL{}", protocol_name(p.protocol), p.node, p.index),
            baud: baud_text(p.baud),
        });
    }
    out
}

pub fn servo_outputs(log: &Log) -> Vec<ServoOutputInfo> {
    let mut out = Vec::new();
    for ch in 1..=32 {
        let Some(f) = log.params.get(&format!("SERVO{ch}_FUNCTION")) else { continue };
        let func = f.value.round() as i32;
        if func <= 0 {
            continue;
        }
        let function = servo_function_name(func);
        let gi = |s: &str, d: i32| log.params.get(&format!("SERVO{ch}_{s}")).map_or(d, |p| p.value.round() as i32);
        out.push(ServoOutputInfo {
            channel: ch,
            function,
            min: gi("MIN", 1100),
            trim: gi("TRIM", 1500),
            max: gi("MAX", 1900),
            reversed: gi("REVERSED", 0) != 0,
            can: crate::dronecan::output_routes(log, ch, func),
        });
    }
    out
}

/// A column in common units: scaled, with the MAVLink "unknown" value turned into `NaN`.
fn scaled<'a>(t: &'a MsgTable, name: &str, scale: f64, unknown: Option<f64>) -> Option<Series<'a>> {
    let c = t.num(name)?;
    if scale == 1.0 && unknown.is_none() {
        return Some(c);
    }
    Some(Cow::Owned(c.iter().map(|&v| if Some(v) == unknown { f64::NAN } else { v * scale }).collect()))
}

/// The first GPS receiver, from DataFlash `GPS` or MAVLink `GPS_RAW_INT`, in degrees, m/s
/// and HDOP.
struct Gps<'a> {
    lat: Option<Series<'a>>,
    lon: Option<Series<'a>>,
    /// Fix type: 3 and up is a 3D fix (both formats).
    status: Option<Series<'a>>,
    speed: Option<Series<'a>>,
    sats: Option<Series<'a>>,
    hdop: Option<Series<'a>>,
}

fn primary_gps(log: &Log) -> Option<Gps<'_>> {
    if let Some(t) = log.table("GPS") {
        return Some(Gps {
            lat: scaled(t, "Lat", 1.0, None),
            lon: scaled(t, "Lng", 1.0, None),
            status: scaled(t, "Status", 1.0, None),
            speed: scaled(t, "Spd", 1.0, None),
            sats: scaled(t, "NSats", 1.0, None),
            hdop: scaled(t, "HDop", 1.0, None),
        });
    }
    let t = log.messages.get("GPS_RAW_INT")?;
    Some(Gps {
        lat: scaled(t, "lat", 1e-7, None),
        lon: scaled(t, "lon", 1e-7, None),
        status: scaled(t, "fix_type", 1.0, None),
        speed: scaled(t, "vel", 0.01, Some(65535.0)),
        sats: scaled(t, "satellites_visible", 1.0, Some(255.0)),
        hdop: scaled(t, "eph", 0.01, Some(65535.0)),
    })
}

/// One battery monitor's samples, from DataFlash `BAT` (any instance) or MAVLink
/// `BATTERY_STATUS` (per `id`) / `SYS_STATUS`, in volts and mAh used.
struct Battery<'a> {
    /// Instance from 0: battery 1 is 0, as `BATT_*` is and `BATT2_*` is 1.
    instance: usize,
    name: String,
    time: Series<'a>,
    volt: Option<Series<'a>>,
    mah: Option<Series<'a>>,
}

impl Battery<'_> {
    /// Parameter prefix of this monitor: `BATT`, `BATT2`, ….
    fn param_prefix(&self) -> String {
        if self.instance == 0 {
            "BATT".into()
        } else {
            format!("BATT{}", self.instance + 1)
        }
    }
}

fn batteries(log: &Log) -> Vec<Battery<'_>> {
    let mut out: Vec<Battery> = log
        .messages
        .values()
        .filter(|t| t.base == "BAT")
        .map(|t| Battery {
            instance: t.instance.unwrap_or(0).max(0) as usize,
            name: t.name.clone(),
            time: Cow::Borrowed(&t.time),
            volt: scaled(t, "Volt", 1.0, None),
            mah: scaled(t, "CurrTot", 1.0, None),
        })
        .collect();
    if out.is_empty() {
        if let Some(t) = log.messages.get("BATTERY_STATUS") {
            // Each id's rows; the total voltage is the sum of the cells sent (a battery with
            // no cell monitoring sends its total in the first ones, 65534 mV at most each).
            let ids = t.num("id");
            let cells: Vec<Cow<[f64]>> = (0..10).filter_map(|i| t.num(&format!("voltages[{i}]"))).collect();
            let used = t.num("current_consumed");
            // (id, time, volts, mAh)
            type Rows = (usize, Vec<f64>, Vec<f64>, Vec<f64>);
            let mut by_id: Vec<Rows> = Vec::new();
            for (i, &ti) in t.time.iter().enumerate() {
                let id = ids.as_ref().map_or(0, |c| c[i].max(0.0) as usize);
                let mv: f64 = cells.iter().map(|c| c[i]).filter(|&v| v > 0.0 && v < 65535.0).sum();
                let mah = used.as_ref().map_or(f64::NAN, |c| if c[i] < 0.0 { f64::NAN } else { c[i] });
                let k = match by_id.iter().position(|b| b.0 == id) {
                    Some(k) => k,
                    None => {
                        by_id.push((id, Vec::new(), Vec::new(), Vec::new()));
                        by_id.len() - 1
                    }
                };
                let b = &mut by_id[k];
                b.1.push(ti);
                b.2.push(if mv > 0.0 { mv * 1e-3 } else { f64::NAN });
                b.3.push(mah);
            }
            by_id.sort_by_key(|b| b.0);
            out.extend(by_id.into_iter().map(|(id, time, volt, mah)| Battery {
                instance: id,
                name: format!("BATTERY_STATUS[{id}]"),
                time: Cow::Owned(time),
                volt: Some(Cow::Owned(volt)),
                mah: Some(Cow::Owned(mah)),
            }));
        } else if let Some(t) = log.messages.get("SYS_STATUS") {
            out.push(Battery {
                instance: 0,
                name: "SYS_STATUS".into(),
                time: Cow::Borrowed(&t.time),
                volt: scaled(t, "voltage_battery", 1e-3, Some(65535.0)),
                mah: None,
            });
        }
    }
    out.sort_by_key(|b| b.instance);
    out
}

/// Each IMU's temperature in °C: DataFlash `IMU.T`, or MAVLink `SCALED_IMU*` (centidegrees,
/// 0 when not sent).
fn imu_temperatures(log: &Log) -> Vec<(String, &[f64], Series<'_>)> {
    let mut out: Vec<(String, &[f64], Series)> = log
        .messages
        .values()
        .filter(|t| t.base == "IMU")
        .filter_map(|t| Some((t.name.clone(), t.time.as_slice(), scaled(t, "T", 1.0, None)?)))
        .collect();
    if out.is_empty() {
        for name in ["SCALED_IMU", "SCALED_IMU2", "SCALED_IMU3"] {
            if let Some(t) = log.messages.get(name) {
                if let Some(c) = scaled(t, "temperature", 0.01, Some(0.0)) {
                    out.push((name.to_string(), &t.time, c));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Servo output `ch` (from 1) over time: DataFlash `RCOU` (C1–C14), `RCO2` (C15–C18) and
/// `RCO3` (C19–C32), or MAVLink `SERVO_OUTPUT_RAW` (port 0 carries outputs 1–16, port 1
/// outputs 17–32).
pub(crate) fn servo_output(log: &Log, ch: usize) -> Option<(Series<'_>, Series<'_>)> {
    let df = servo_output_message(ch);
    if let Some(t) = log.messages.get(df) {
        return Some((Cow::Borrowed(&t.time), t.num(&format!("C{ch}"))?));
    }
    let t = log.messages.get("SERVO_OUTPUT_RAW")?;
    let (port, n) = if ch <= 16 { (0.0, ch) } else { (1.0, ch - 16) };
    let col = t.num(&format!("servo{n}_raw"))?;
    match t.num("port") {
        Some(p) if p.iter().any(|&x| x != 0.0) => {
            let rows: Vec<usize> = (0..col.len()).filter(|&i| p[i] == port).collect();
            Some((
                Cow::Owned(rows.iter().map(|&i| t.time[i]).collect()),
                Cow::Owned(rows.iter().map(|&i| col[i]).collect()),
            ))
        }
        _ if port == 0.0 => Some((Cow::Borrowed(&t.time), col)),
        _ => None,
    }
}

/// The DataFlash message logging servo output `ch` (from 1).
fn servo_output_message(ch: usize) -> &'static str {
    match ch {
        1..=14 => "RCOU",
        15..=18 => "RCO2",
        _ => "RCO3",
    }
}

/// The field to plot for servo output `ch` (from 1), as [`servo_output`] finds it.
pub(crate) fn servo_output_field(log: &Log, ch: usize) -> Option<String> {
    let df = servo_output_message(ch);
    if log.messages.get(df).is_some_and(|t| t.num(&format!("C{ch}")).is_some()) {
        return Some(format!("{df}.C{ch}"));
    }
    let t = log.messages.get("SERVO_OUTPUT_RAW")?;
    let n = if ch <= 16 { ch } else { ch - 16 };
    // Outputs 17-32 are port 1's.
    if ch > 16 && !t.num("port").is_some_and(|port| port.contains(&1.0)) {
        return None;
    }
    t.num(&format!("servo{n}_raw"))?;
    Some(format!("SERVO_OUTPUT_RAW.servo{n}_raw"))
}

/// What a servo output field drives, from its channel's `SERVOn_FUNCTION`: `Motor1` for
/// `RCOU.C1` when SERVO1_FUNCTION is 33. `msg` is a table name: `RCOU`, `RCO2`, `RCO3`, or
/// `SERVO_OUTPUT_RAW` in a .tlog (channels 1 to 16; a .tlog's ports share one table, so
/// a second port's outputs aren't named). None for other fields and for a disabled or
/// unset output.
pub(crate) fn servo_field_function(log: &std::sync::Arc<Log>, msg: &str, field: &str) -> Option<String> {
    let ch: usize = match msg {
        "RCOU" | "RCO2" | "RCO3" => {
            let ch = field.strip_prefix('C')?.parse().ok()?;
            (servo_output_message(ch) == msg).then_some(ch)?
        }
        "SERVO_OUTPUT_RAW" => {
            // Rows of port 1 (outputs 17-32) share the columns: then a column is two
            // outputs, and has no one name.
            log.messages.get(msg)?;
            if tlog_has_second_port(log) {
                return None;
            }
            field.strip_prefix("servo")?.strip_suffix("_raw")?.parse().ok()?
        }
        _ => return None,
    };
    let func = log.params.get(&format!("SERVO{ch}_FUNCTION"))?.value.round() as i32;
    if func <= 0 {
        return None;
    }
    Some(servo_function_name(func))
}

/// Whether a .tlog's SERVO_OUTPUT_RAW has rows of port 1. Asked for every servo field
/// shown, every frame: worked out once per log (a Weak keeps the key from being reused).
fn tlog_has_second_port(log: &std::sync::Arc<Log>) -> bool {
    thread_local! {
        static SEEN: std::cell::RefCell<Vec<(std::sync::Weak<Log>, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    SEEN.with_borrow_mut(|seen| {
        seen.retain(|(w, _)| w.strong_count() > 0);
        if let Some((_, b)) = seen.iter().find(|(w, _)| std::ptr::eq(w.as_ptr(), std::sync::Arc::as_ptr(log))) {
            return *b;
        }
        let b = log
            .messages
            .get("SERVO_OUTPUT_RAW")
            .and_then(|t| t.num("port"))
            .is_some_and(|p| p.iter().any(|&x| x != 0.0));
        seen.push((std::sync::Arc::downgrade(log), b));
        b
    })
}

/// The name of a `SERVOn_FUNCTION` value, or `Func N` for one this build doesn't know.
pub(crate) fn servo_function_name(func: i32) -> String {
    SERVO_FUNCTIONS.iter().find(|(k, _)| *k == func).map_or_else(|| format!("Func {func}"), |(_, n)| n.to_string())
}

/// What the servo output fields in a parsed expression drive: `RCOU.C1: Motor1`, one per
/// line.
pub(crate) fn servo_functions_in(log: &std::sync::Arc<Log>, p: &expr::Expr) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (m, f) in p.fields() {
        if let Some(name) = servo_field_function(log, &m, &f) {
            let line = format!("{m}.{f}: {name}");
            if !out.contains(&line) {
                out.push(line);
            }
        }
    }
    out
}

pub fn flight_summary(log: &Log) -> FlightSummary {
    let mut fs = FlightSummary {
        // Armed duration from Arm / Disarm event pairs.
        armed_s: crate::pid_review::armed_spans(log).iter().map(|(a, b)| b - a).sum(),
        ..Default::default()
    };

    // Distance, max groundspeed, satellites, HDOP from GPS.
    if let Some(g) = primary_gps(log) {
        if let (Some(lat), Some(lon)) = (&g.lat, &g.lon) {
            let n = lat.len().min(lon.len());
            let mut prev: Option<(f64, f64)> = None;
            for i in 0..n {
                if g.status.as_ref().is_some_and(|s| s.get(i).copied().unwrap_or(0.0) < 3.0) {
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
        if let Some(spd) = &g.speed {
            fs.max_speed_ms = spd.iter().copied().filter(|v| v.is_finite()).reduce(f64::max);
        }
        if let Some(ns) = &g.sats {
            let (mut lo, mut hi) = (u32::MAX, 0u32);
            for &s in ns.iter() {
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
        if let Some(hd) = &g.hdop {
            fs.gps_min_hdop = hd.iter().copied().filter(|v| v.is_finite() && *v > 0.0).reduce(f64::min);
        }
    }

    // Max relative altitude from POS.RelHomeAlt or BARO.Alt.
    let alt_col = log
        .messages
        .get("POS")
        .and_then(|t| t.num("RelHomeAlt"))
        .or_else(|| log.table("BARO").and_then(|t| t.num("Alt")))
        .or_else(|| log.messages.get("GLOBAL_POSITION_INT").and_then(|t| scaled(t, "relative_alt", 1e-3, None)));
    if let Some(a) = alt_col {
        fs.max_alt_m = a.iter().copied().filter(|v| v.is_finite()).reduce(f64::max);
    }

    // Battery voltage min/max and mAh used, from the first battery.
    if let Some(b) = batteries(log).first() {
        if let Some(volt) = &b.volt {
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for &v in volt.iter() {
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
        if let Some(ct) = &b.mah {
            fs.batt_mah = ct.iter().copied().filter(|v| v.is_finite() && *v >= 0.0).reduce(f64::max);
        }
    }

    fs
}

pub fn health_checks(log: &Log) -> Vec<HealthItem> {
    health_checks_with(log, &crate::faults::analyze(log))
}

/// [`health_checks`], given the log's faults.
fn health_checks_with(log: &Log, faults: &crate::faults::Faults) -> Vec<HealthItem> {
    let mut items = Vec::new();

    // 0. What the firmware itself recorded as faults (`faults.rs`).
    if let Some(w) = faults.watchdogs.first() {
        items.push(HealthItem {
            severity: Severity::Error,
            category: "Watchdog",
            summary: "Watchdog reset before this boot (see Faults)".into(),
            time: Some(w.time),
        });
    }
    let raised = faults.errors.iter().fold(0u32, |m, e| m | e.new);
    if let (true, Some(first)) = (raised != 0, faults.errors.first()) {
        items.push(HealthItem {
            severity: Severity::Error,
            category: "Internal",
            summary: format!("Internal errors: {}", crate::faults::error_names(raised).join(", ")),
            time: Some(first.time),
        });
    }
    if let Some(worst) = faults.stalls.iter().max_by(|a, b| a.max_delay_ms.total_cmp(&b.max_delay_ms)) {
        let n = faults.stalls.len();
        let times = if n == 1 { String::new() } else { format!(", {n} times") };
        items.push(HealthItem {
            severity: Severity::Error,
            category: "Loop",
            summary: format!("Main loop stuck ({:.0} ms max{times})", worst.max_delay_ms),
            time: Some(worst.start),
        });
    }

    // 1. Vibration & clipping (`VIBE`).
    let mut max_vibe = 0.0f64;
    let mut max_vibe_t = None;
    let mut clip_total = 0.0f64;
    let mut clip_t = None;
    // DataFlash VIBE, or MAVLink VIBRATION (the same numbers under other names).
    for t in log.messages.values().filter(|t| t.base == "VIBE" || t.base == "VIBRATION") {
        let axes = ["VibeX", "VibeY", "VibeZ", "vibration_x", "vibration_y", "vibration_z"];
        for col in axes.iter().filter_map(|c| t.num(c)) {
            for (i, &v) in col.iter().enumerate() {
                if v.is_finite() && v > max_vibe {
                    max_vibe = v;
                    max_vibe_t = t.time.get(i).copied();
                }
            }
        }
        // One counter per IMU: `Clip` in each VIBE instance, or `Clip0`..`Clip2` in one
        // message (older firmware, and MAVLink's `clipping_0`..`clipping_2`). Counts add up;
        // the first clip is the earliest anywhere.
        let clips = ["Clip", "Clip0", "Clip1", "Clip2", "clipping_0", "clipping_1", "clipping_2"];
        for clip in clips.iter().filter_map(|c| t.num(c)) {
            let mut prev = 0.0;
            for (i, &c) in clip.iter().enumerate() {
                if c.is_finite() && c > prev {
                    if prev == 0.0 {
                        if let Some(&ti) = t.time.get(i) {
                            clip_t = Some(clip_t.map_or(ti, |c: f64| c.min(ti)));
                        }
                    }
                    prev = c;
                }
            }
            clip_total += prev;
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

    // 2. Power: Vcc and the power status flags (`POWR.Vcc` / `Flags`, or `POWER_STATUS.Vcc` / `flags`).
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
        // AP_HAL::AnalogIn::PowerStatusFlag (MAV_POWER_STATUS): BRICK_VALID 1, PERIPH_OVERCURRENT 8,
        // PERIPH_HIPOWER_OVERCURRENT 16. Brick power lost counts only once it was seen
        // valid: boards that cannot sense it never set the flag.
        if let Some(flags) = t.num("Flags").or_else(|| t.num("flags")) {
            let (mut brick_seen, mut lost, mut overcurrent) = (false, None, None);
            for (i, &f) in flags.iter().enumerate() {
                if !f.is_finite() {
                    continue;
                }
                let f = f as u32;
                let at = t.time.get(i).copied();
                if f & 1 != 0 {
                    brick_seen = true;
                } else if brick_seen && lost.is_none() {
                    lost = Some(at);
                }
                if f & (8 | 16) != 0 && overcurrent.is_none() {
                    overcurrent = Some(at);
                }
            }
            if let Some(time) = lost {
                items.push(HealthItem {
                    severity: Severity::Error,
                    category: "Power",
                    summary: "Main power brick reported invalid".into(),
                    time,
                });
            }
            if let Some(time) = overcurrent {
                items.push(HealthItem {
                    severity: Severity::Warn,
                    category: "Power",
                    summary: "Peripheral supply over-current".into(),
                    time,
                });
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

    // 5. IMU temperature: the hottest of all IMUs.
    let (mut max_t, mut at_t, mut hot) = (f64::NEG_INFINITY, None, String::new());
    let imus = imu_temperatures(log);
    for (name, time, temp) in &imus {
        for (i, &c) in temp.iter().enumerate() {
            if c.is_finite() && c > max_t {
                max_t = c;
                at_t = time.get(i).copied();
                hot = name.clone();
            }
        }
    }
    let on = if imus.len() > 1 { format!(" on {hot}") } else { String::new() };
    if max_t >= 85.0 {
        items.push(HealthItem {
            severity: Severity::Error,
            category: "IMU Temp",
            summary: format!("High IMU temperature ({max_t:.1} °C{on})"),
            time: at_t,
        });
    } else if max_t >= 75.0 {
        items.push(HealthItem {
            severity: Severity::Warn,
            category: "IMU Temp",
            summary: format!("Warm IMU temperature ({max_t:.1} °C{on})"),
            time: at_t,
        });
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

    // 10. EKF lane switches (`PI`) & fault status (`FS`). The primary lane is one for all
    // cores: every instance of XKF4 (or NKF4) logs the same `PI`, so it's checked once per
    // EKF; the fault status is per core.
    let mut lanes_checked: Vec<&str> = Vec::new();
    for t in log.messages.values().filter(|t| matches!(t.base.as_str(), "XKF4" | "NKF4")) {
        if let Some(pi) = t.num("PI").filter(|_| !lanes_checked.contains(&t.base.as_str())) {
            lanes_checked.push(t.base.as_str());
            let n = pi.len().min(t.time.len());
            let mut prev: Option<i32> = None;
            for (i, &p_val) in pi.iter().enumerate().take(n) {
                if !p_val.is_finite() {
                    continue;
                }
                // A change while disarmed (between flights) isn't an in-flight switch.
                if !in_armed_or_all(t.time[i]) {
                    prev = None;
                    continue;
                }
                let cur = p_val.round() as i32;
                if let Some(p) = prev {
                    if cur != p {
                        items.push(HealthItem {
                            severity: Severity::Warn,
                            category: "EKF",
                            summary: format!("EKF switched primary lane ({p} → {cur}) on {}", t.base),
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

    // 11. Battery threshold check, per monitor (`BAT.Volt` vs `BATTn_CRT_VOLT` / `BATTn_LOW_VOLT`).
    let bats = batteries(log);
    for b in &bats {
        let Some(volt) = &b.volt else { continue };
        let (mut min_v, mut min_t) = (f64::INFINITY, None);
        for (i, &v) in volt.iter().enumerate() {
            if v.is_finite() && v > 0.5 && v < min_v {
                min_v = v;
                min_t = b.time.get(i).copied();
            }
        }
        if !min_v.is_finite() {
            continue;
        }
        let p = b.param_prefix();
        let crit = log.params.get(&format!("{p}_CRT_VOLT")).map_or(0.0, |p| p.value);
        let low = log.params.get(&format!("{p}_LOW_VOLT")).map_or(0.0, |p| p.value);
        let which = if bats.len() > 1 { format!(" {}", b.name) } else { String::new() };
        if crit > 0.0 && min_v < crit {
            items.push(HealthItem {
                severity: Severity::Error,
                category: "Battery",
                summary: format!("Battery{which} below critical threshold ({min_v:.2} V < {crit:.2} V)"),
                time: min_t,
            });
        } else if low > 0.0 && min_v < low {
            items.push(HealthItem {
                severity: Severity::Warn,
                category: "Battery",
                summary: format!("Battery{which} below low threshold ({min_v:.2} V < {low:.2} V)"),
                time: min_t,
            });
        }
    }

    // 12. RC input dropouts / zeroed channels (while armed) & RSSI.
    if !armed.is_empty() {
        if let Some(t) = log.messages.get("RCIN") {
            // Throttle (channel 3) at zero: the receiver's no-signal output.
            let c3 = t.num("C3");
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
                        let c3_zero = c3.as_ref().and_then(|c| c.get(i)).is_some_and(|&v| v.is_finite() && v <= 0.0);
                        if c3_zero {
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
    // DataFlash RSSI (0–1), or MAVLink RC_CHANNELS (0–254, 255 unknown).
    let rssi = log.messages.get("RSSI").and_then(|t| Some((t, scaled(t, "RXRSSI", 1.0, None)?))).or_else(|| {
        log.messages.get("RC_CHANNELS").and_then(|t| Some((t, scaled(t, "rssi", 1.0 / 254.0, Some(255.0))?)))
    });
    if let Some((t, rx)) = rssi {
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

    // 13. Motor saturation (servo outputs assigned to motors, while armed). QuadPlane's
    // motors take `Q_M_PWM_MAX`.
    if !armed.is_empty() {
        let mot_pwm_max =
            log.params.get("MOT_PWM_MAX").or_else(|| log.params.get("Q_M_PWM_MAX")).map_or(0.0, |p| p.value);
        for ch in 1..=32 {
            let Some(f) = log.params.get(&format!("SERVO{ch}_FUNCTION")) else { continue };
            let func = f.value.round() as i32;
            if !matches!(func, 33..=40 | 82..=85 | 160..=179) {
                continue;
            }
            let Some((time, col)) = servo_output(log, ch) else { continue };
            let max_pwm = if mot_pwm_max > 0.0 {
                mot_pwm_max
            } else {
                log.params.get(&format!("SERVO{ch}_MAX")).map_or(1950.0, |p| p.value)
            };
            let thresh = max_pwm - 15.0;
            let n = col.len().min(time.len());
            let mut sat_start: Option<f64> = None;
            let mut first_sat: Option<(f64, f64)> = None;
            for (i, &val) in col.iter().enumerate().take(n) {
                let ts = time[i];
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
        LogFormat::Csv => 0.0,
    };
    let mut stats: Vec<StreamStat> = log
        .messages
        .values()
        .filter(|t| !t.is_empty())
        .map(|t| {
            let mut row_bytes = header_bytes;
            for (f, col) in t.fields.iter().zip(&t.columns) {
                row_bytes += match col {
                    Column::Num(_) | Column::F32(_) => match f.kind {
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
                    // Not decoded yet (a DataFlash log): the field's size as logged.
                    Column::Lazy(_) => dataflash::type_size(f.kind).unwrap_or(4) as f64,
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
        // Accelerometer and gyro ids differ for the same chip (ACC_MPU6000, GYR_MPU6000).
        let imu = decode_devid("IMU", "INS_ACC_ID", 2 | (1 << 3) | (0x13 << 16));
        assert_eq!((imu.bus_type, imu.bus, imu.address, imu.chip.as_str()), ("SPI", 1, 0, "MPU6000"));
        assert_eq!(decode_devid("IMU", "INS_GYR_ID", 2 | (0x21 << 16)).chip, "MPU6000");
        assert_eq!(decode_devid("IMU", "INS_ACC_ID", 2 | (0x34 << 16)).chip, "ICM42688");
        let mag = decode_devid("Compass", "COMPASS_DEV_ID", 1 | (0x0E << 8) | (0x09 << 16));
        assert_eq!((mag.bus_type, mag.bus, mag.address, mag.chip.as_str()), ("I2C", 0, 0x0E, "AK09916"));
        assert_eq!(decode_devid("Baro", "BARO1_DEVID", 2 | (0x0B << 16)).chip, "MS5611");
        assert_eq!(decode_devid("Airspeed", "ARSPD_DEVID", 1 | (0x02 << 16)).chip, "MS4525");
        let can = decode_devid("Baro", "BARO1_DEVID", 3 | (2 << 3) | (125 << 8) | (0x42 << 16));
        assert_eq!((can.bus_type, can.bus, can.address), ("DroneCAN", 2, 125));
        assert!(can.chip.contains("DroneCAN"));
        let unk = decode_devid("Baro", "BARO2_DEVID", 1 | (0x77 << 8) | (0xFE << 16));
        assert_eq!(unk.chip, "type 0xFE");
    }

    #[test]
    fn servo_fields_name_what_they_drive() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        set_param(&mut log, "SERVO1_FUNCTION", 33.0);
        set_param(&mut log, "SERVO2_FUNCTION", 0.0);
        set_param(&mut log, "SERVO15_FUNCTION", 4.0);
        set_param(&mut log, "SERVO20_FUNCTION", 26.0);
        set_param(&mut log, "SERVO3_FUNCTION", 999.0);
        let a = std::sync::Arc::new(log.clone());
        let f = |m: &str, x: &str| servo_field_function(&a, m, x);
        assert_eq!(f("RCOU", "C1").as_deref(), Some("Motor1"));
        assert_eq!(f("RCOU", "C2"), None, "disabled");
        assert_eq!(f("RCOU", "C4"), None, "not set");
        assert_eq!(f("RCOU", "C3").as_deref(), Some("Func 999"));
        assert_eq!(f("RCO2", "C15").as_deref(), Some("Aileron"));
        assert_eq!(f("RCOU", "C15"), None, "channel 15 is logged in RCO2");
        assert_eq!(f("RCO3", "C20").as_deref(), Some("GroundSteering"));
        assert_eq!(f("RCOU", "TimeUS"), None);
        assert_eq!(f("ATT", "C1"), None);
        assert_eq!(f("SERVO_OUTPUT_RAW", "servo1_raw"), None, "no such table");
        let table = |ports: Vec<f64>| logcore::MsgTable {
            name: "SERVO_OUTPUT_RAW".into(),
            base: "SERVO_OUTPUT_RAW".into(),
            instance: None,
            fields: ["port", "servo1_raw"].map(|n| logcore::FieldMeta { name: n.into(), ..Default::default() }).into(),
            columns: vec![logcore::Column::Num(ports.clone()), logcore::Column::Num(vec![1500.0; ports.len()])],
            time: (0..ports.len()).map(|i| i as f64).collect(),
        };
        log.messages.insert("SERVO_OUTPUT_RAW".into(), table(vec![0.0, 0.0]));
        let a = std::sync::Arc::new(log.clone());
        let f = |m: &str, x: &str| servo_field_function(&a, m, x);
        assert_eq!(f("SERVO_OUTPUT_RAW", "servo1_raw").as_deref(), Some("Motor1"));
        // with port 1's rows (outputs 17-32) in the same column, no one name fits
        log.messages.insert("SERVO_OUTPUT_RAW".into(), table(vec![0.0, 1.0]));
        let a = std::sync::Arc::new(log.clone());
        assert_eq!(servo_field_function(&a, "SERVO_OUTPUT_RAW", "servo1_raw"), None);
        assert_eq!(
            servo_functions_in(&a, &expr::parse("RCOU.C1 - RCOU.C1 + RCO2.C15").unwrap()),
            vec!["RCOU.C1: Motor1", "RCO2.C15: Aileron"]
        );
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
        set_param(&mut log, "SERIAL6_PROTOCOL", 36.0);
        set_param(&mut log, "SERIAL7_PROTOCOL", 19.0);
        set_param(&mut log, "SERVO5_FUNCTION", 75.0);
        set_param(&mut log, "SERVO1_FUNCTION", 33.0);
        set_param(&mut log, "SERVO2_FUNCTION", 34.0);
        set_param(&mut log, "SERVO3_FUNCTION", 4.0);
        set_param(&mut log, "SERVO3_REVERSED", 1.0);
        set_param(&mut log, "SERVO4_FUNCTION", 0.0);
        set_param(&mut log, "COMPASS_DEV_ID", (1 | (0x1E << 8) | (0x09 << 16)) as f64);
        set_param(&mut log, "COMPASS_ORIENT", 8.0);
        set_param(&mut log, "COMPASS_EXTERNAL", 1.0);

        let r = analyze(&log);
        assert_eq!(r.serials.len(), 5);
        assert_eq!((r.serials[3].protocol.as_str(), r.serials[4].protocol.as_str()), ("AHRS", "RobotisServo"));
        assert_eq!((r.serials[0].protocol.as_str(), r.serials[0].baud.as_str()), ("MAVLink2", "57600"));
        assert_eq!((r.serials[1].protocol.as_str(), r.serials[1].baud.as_str()), ("GPS", "230400"));
        assert_eq!((r.serials[2].protocol.as_str(), r.serials[2].baud.as_str()), ("ESC Telemetry", "115200"));
        assert_eq!(r.servos.len(), 4);
        assert_eq!(r.servos[3].function, "TiltMotorFrontLeft");
        assert_eq!(r.servos[0].function, "Motor1");
        assert_eq!((r.servos[2].function.as_str(), r.servos[2].reversed), ("Aileron", true));
        assert_eq!(r.sensors[0].orientation, "Roll 180 (ext)");
    }

    #[test]
    fn power_status_flags() {
        let power = |flags: Vec<f64>| {
            let mut log = Log::new(LogFormat::DataFlashBin);
            let n = flags.len();
            let t: Vec<f64> = (0..n).map(|i| i as f64).collect();
            log.messages.insert("POWR".into(), table("POWR", &[("Vcc", 'f', vec![5.0; n]), ("Flags", 'H', flags)], t));
            health_checks(&log).into_iter().filter(|i| i.category == "Power").map(|i| i.summary).collect::<Vec<_>>()
        };
        // Healthy (brick valid, USB), and a board that cannot sense its brick: nothing to report.
        assert!(power(vec![5.0, 5.0]).is_empty());
        assert!(power(vec![4.0, 4.0]).is_empty());
        assert_eq!(power(vec![1.0, 0.0, 1.0]), ["Main power brick reported invalid"]);
        assert_eq!(power(vec![1.0, 1.0 + 8.0]), ["Peripheral supply over-current"]);
    }

    /// One report per EKF however many cores log `PI`, and none for a change between flights.
    #[test]
    fn ekf_lane_switch_once_and_only_in_flight() {
        let lanes = |pi: Vec<f64>| {
            let mut log = Log::new(LogFormat::DataFlashBin);
            for (t0, t1) in [(0.0, 10.0), (20.0, 30.0)] {
                log.events.push(Event { time: t0, kind: EventKind::Arm, desc: "Armed".into() });
                log.events.push(Event { time: t1, kind: EventKind::Disarm, desc: "Disarmed".into() });
            }
            let t = vec![2.0, 8.0, 15.0, 22.0, 28.0];
            for name in ["XKF4[0]", "XKF4[1]"] {
                log.messages.insert(name.into(), table(name, &[("PI", 'B', pi.clone())], t.clone()));
            }
            health_checks(&log).into_iter().filter(|i| i.category == "EKF").map(|i| i.summary).collect::<Vec<_>>()
        };
        // Lane 0 through the first flight, 1 from the ground (15 s) on: no switch in flight.
        assert!(lanes(vec![0.0, 0.0, 1.0, 1.0, 1.0]).is_empty());
        // A switch in the first flight: once, though both cores log it.
        assert_eq!(lanes(vec![0.0, 1.0, 1.0, 1.0, 1.0]), ["EKF switched primary lane (0 → 1) on XKF4"]);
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
        set_param(&mut log, "INS_ACC_ID", (2 | (0x34 << 16)) as f64);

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

    fn with_instance(mut t: MsgTable, i: i64) -> MsgTable {
        t.name = format!("{}[{i}]", t.base);
        t.instance = Some(i);
        t
    }

    #[test]
    fn tlog_summary_and_health_read_mavlink_messages() {
        let mut log = Log::new(LogFormat::Tlog);
        log.t_min = 0.0;
        log.t_max = 30.0;
        log.events.push(Event { time: 2.0, kind: EventKind::Arm, desc: "ARMED".into() });
        log.events.push(Event { time: 25.0, kind: EventKind::Disarm, desc: "DISARMED".into() });
        // Two fixes 0.001° of latitude apart (~111 m), 12 m/s, 9..11 sats, HDOP 0.8.
        log.messages.insert(
            "GPS_RAW_INT".into(),
            table(
                "GPS_RAW_INT",
                &[
                    ("lat", 'i', vec![-353_620_000.0, -353_610_000.0, -353_610_000.0]),
                    ("lon", 'i', vec![1_491_650_000.0; 3]),
                    ("fix_type", 'B', vec![3.0, 3.0, 1.0]),
                    ("vel", 'H', vec![0.0, 1200.0, 65535.0]),
                    ("satellites_visible", 'B', vec![9.0, 11.0, 255.0]),
                    ("eph", 'H', vec![120.0, 80.0, 65535.0]),
                ],
                vec![3.0, 4.0, 5.0],
            ),
        );
        log.messages.insert(
            "GLOBAL_POSITION_INT".into(),
            table("GLOBAL_POSITION_INT", &[("relative_alt", 'i', vec![0.0, 41_500.0])], vec![3.0, 4.0]),
        );
        // Battery 1 sends cells; 65535 marks the unused ones.
        let mut cols: Vec<(String, char, Vec<f64>)> = (0..10)
            .map(|i| (format!("voltages[{i}]"), 'H', if i < 3 { vec![4100.0, 3500.0] } else { vec![65535.0; 2] }))
            .collect();
        cols.push(("id".into(), 'B', vec![0.0, 0.0]));
        cols.push(("current_consumed".into(), 'i', vec![10.0, 1234.0]));
        let cols: Vec<(&str, char, Vec<f64>)> = cols.iter().map(|(n, k, v)| (n.as_str(), *k, v.clone())).collect();
        log.messages.insert("BATTERY_STATUS".into(), table("BATTERY_STATUS", &cols, vec![3.0, 20.0]));
        set_param(&mut log, "BATT_CRT_VOLT", 10.8);
        log.messages.insert(
            "VIBRATION".into(),
            table(
                "VIBRATION",
                &[("vibration_x", 'f', vec![5.0, 45.0]), ("clipping_0", 'I', vec![0.0, 3.0])],
                vec![3.0, 9.0],
            ),
        );
        log.messages.insert(
            "SCALED_IMU2".into(),
            table("SCALED_IMU2", &[("temperature", 'h', vec![0.0, 7800.0])], vec![3.0, 11.0]),
        );

        let fs = flight_summary(&log);
        assert!((fs.distance_m - 111.3).abs() < 0.5, "{}", fs.distance_m);
        assert_eq!(fs.max_speed_ms, Some(12.0));
        assert_eq!(fs.gps_sats, Some((9, 11)));
        assert_eq!(fs.gps_min_hdop, Some(0.8));
        assert_eq!(fs.max_alt_m, Some(41.5));
        assert_eq!((fs.batt_min_v, fs.batt_max_v, fs.batt_mah), (Some(10.5), Some(12.3), Some(1234.0)));

        let h = health_checks(&log);
        let has = |cat: &str, text: &str, t: Option<f64>| {
            h.iter().any(|i| i.category == cat && i.summary.contains(text) && i.time == t)
        };
        assert!(has("Battery", "critical", Some(20.0)), "{h:?}");
        assert!(has("Vibration", "Elevated", Some(9.0)), "{h:?}");
        assert!(has("Clipping", "3 events", Some(9.0)), "{h:?}");
        assert!(has("IMU Temp", "78.0", Some(11.0)), "{h:?}");
    }

    #[test]
    fn health_checks_cover_every_instance_and_output() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.t_min = 0.0;
        log.t_max = 30.0;
        log.events.push(Event { time: 2.0, kind: EventKind::Arm, desc: "Armed".into() });
        log.events.push(Event { time: 25.0, kind: EventKind::Disarm, desc: "Disarmed".into() });
        // The second IMU runs hot; the first doesn't.
        for (i, temp) in [(0, 45.0), (1, 88.0)] {
            let t = with_instance(table("IMU", &[("T", 'f', vec![40.0, temp])], vec![3.0, 7.0]), i);
            log.messages.insert(t.name.clone(), t);
        }
        // The second battery drops below its own low threshold.
        set_param(&mut log, "BATT_LOW_VOLT", 10.0);
        set_param(&mut log, "BATT2_LOW_VOLT", 22.0);
        for (i, v) in [(0, 11.0), (1, 21.5)] {
            let t = with_instance(table("BAT", &[("Volt", 'f', vec![v + 1.0, v])], vec![3.0, 12.0]), i);
            log.messages.insert(t.name.clone(), t);
        }
        // A QuadPlane lift motor on output 15 (logged in RCO2) at Q_M_PWM_MAX.
        set_param(&mut log, "SERVO15_FUNCTION", 36.0);
        set_param(&mut log, "Q_M_PWM_MAX", 1900.0);
        log.messages.insert(
            "RCO2".into(),
            table("RCO2", &[("C15", 'H', vec![1500.0, 1895.0, 1900.0, 1500.0])], vec![5.0, 15.0, 16.5, 18.0]),
        );

        let h = health_checks(&log);
        let has = |cat: &str, text: &str, t: Option<f64>| {
            h.iter().any(|i| i.category == cat && i.summary.contains(text) && i.time == t)
        };
        assert!(has("IMU Temp", "IMU[1]", Some(7.0)), "{h:?}");
        assert!(has("Battery", "BAT[1] below low", Some(12.0)), "{h:?}");
        assert!(!has("Battery", "BAT[0]", Some(12.0)), "{h:?}");
        assert!(has("Motors", "Ch 15 saturated", Some(15.0)), "{h:?}");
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
        let body = &src[src.find("/// A column in common units").unwrap()..src.find("pub fn stream_stats").unwrap()];
        // The checks read the faults too.
        let body = format!("{body}{}", include_str!("faults.rs"));
        let mut missing = Vec::new();
        for pat in ["messages.get(\"", "base == \""] {
            for (i, _) in body.match_indices(pat) {
                let rest = &body[i + pat.len()..];
                let name = &rest[..rest.find('"').unwrap()];
                let name = name.split('[').next().unwrap();
                // MAVLink (.tlog) messages have underscores; DataFlash names don't.
                if name.contains('_') || name.is_empty() || name.len() > 4 {
                    continue;
                }
                if !SUMMARY_MESSAGES.contains(&name) {
                    missing.push(name.to_string());
                }
            }
        }
        assert!(missing.is_empty(), "add to SUMMARY_MESSAGES: {missing:?}");
    }

    /// What newer firmware has more of: outputs past 16, motors past 12, IMUs past 3, and
    /// the bauds given by number.
    #[test]
    fn hardware_past_the_first_few_is_listed() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        for (ch, f) in [(1, 160.0), (17, 179.0), (18, 184.0), (32, 181.0)] {
            set_param(&mut log, &format!("SERVO{ch}_FUNCTION"), f);
        }
        set_param(&mut log, "INS4_ACC_ID", decode_id(2, 0x34));
        set_param(&mut log, "INS4_POS_X", 0.1);
        set_param(&mut log, "INS5_GYR_ID", decode_id(2, 0x3B));
        for (port, baud) in [(1, 100.0), (2, 420.0), (3, 57.0), (4, 3000000.0)] {
            set_param(&mut log, &format!("SERIAL{port}_PROTOCOL"), 23.0);
            set_param(&mut log, &format!("SERIAL{port}_BAUD"), baud);
        }
        let r = analyze(&log);
        let servos: Vec<_> = r.servos.iter().map(|s| (s.channel, s.function.as_str())).collect();
        assert_eq!(servos, [(1, "Motor13"), (17, "Motor32"), (18, "Actuator1"), (32, "Lights1")]);
        let imus: Vec<_> = r.sensors.iter().map(|s| (s.param.as_str(), s.chip.as_str(), s.offset_m)).collect();
        assert_eq!(imus, [("INS4_ACC_ID", "ICM42688", Some([0.1, 0.0, 0.0])), ("INS5_GYR_ID", "ICM45686", None)]);
        let bauds: Vec<_> = r.serials.iter().map(|s| s.baud.as_str()).collect();
        assert_eq!(bauds, ["100000", "420000", "57600", "3000000"]);
    }

    /// A DEVID on SPI bus `bus` with this device type.
    fn decode_id(bus: u32, devtype: u32) -> f64 {
        (2 | (bus << 3) | (devtype << 16)) as f64
    }

    /// A motor past the twelfth counts as one when its output saturates.
    #[test]
    fn a_thirteenth_motor_saturates_too() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.events.push(Event { time: 1.0, kind: EventKind::Arm, desc: "Armed".into() });
        log.t_max = 20.0;
        set_param(&mut log, "SERVO1_FUNCTION", 160.0);
        set_param(&mut log, "MOT_PWM_MAX", 2000.0);
        log.messages.insert(
            "RCOU".into(),
            table("RCOU", &[("C1", 'H', vec![1500.0, 2000.0, 2000.0, 1500.0])], vec![5.0, 10.0, 12.0, 13.0]),
        );
        let h = health_checks(&log);
        assert!(h.iter().any(|i| i.category == "Motors" && i.summary.contains("Ch 1 saturated")), "{h:?}");
    }
}
