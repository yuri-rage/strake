//! Vehicle-specific decoding tables: flight modes, events, error subsystems.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VehicleType {
    Copter,
    Plane,
    Rover,
    Sub,
    Tracker,
    Blimp,
    #[default]
    Unknown,
}

impl VehicleType {
    pub fn from_firmware_string(s: &str) -> Self {
        let s = s.trim_start();
        if s.starts_with("ArduCopter") || s.starts_with("APM:Copter") {
            VehicleType::Copter
        } else if s.starts_with("ArduPlane") || s.starts_with("APM:Plane") {
            VehicleType::Plane
        } else if s.starts_with("ArduRover") || s.starts_with("APMrover2") || s.starts_with("APM:Rover") {
            VehicleType::Rover
        } else if s.starts_with("ArduSub") {
            VehicleType::Sub
        } else if s.starts_with("AntennaTracker") {
            VehicleType::Tracker
        } else if s.starts_with("Blimp") {
            VehicleType::Blimp
        } else {
            VehicleType::Unknown
        }
    }

    /// From VER.BU (APM_BUILD_DIRECTORY values).
    pub fn from_apm_build(b: i64) -> Self {
        match b {
            1 => VehicleType::Rover,
            2 | 13 => VehicleType::Copter,
            3 => VehicleType::Plane,
            4 => VehicleType::Tracker,
            7 => VehicleType::Sub,
            12 => VehicleType::Blimp,
            _ => VehicleType::Unknown,
        }
    }

    /// From MAVLink HEARTBEAT.type (MAV_TYPE).
    pub fn from_mav_type(t: u32) -> Self {
        match t {
            1 | 16 | 19..=25 | 28 => VehicleType::Plane,
            2..=4 | 13..=15 | 29 | 35 => VehicleType::Copter,
            10 | 11 => VehicleType::Rover,
            12 => VehicleType::Sub,
            5 => VehicleType::Tracker,
            7 => VehicleType::Blimp,
            _ => VehicleType::Unknown,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            VehicleType::Copter => "Copter",
            VehicleType::Plane => "Plane",
            VehicleType::Rover => "Rover",
            VehicleType::Sub => "Sub",
            VehicleType::Tracker => "Tracker",
            VehicleType::Blimp => "Blimp",
            VehicleType::Unknown => "Unknown",
        }
    }

    /// Flight modes by number.
    pub fn modes(&self) -> &'static [(u32, &'static str)] {
        match self {
            VehicleType::Copter => COPTER_MODES,
            VehicleType::Plane => PLANE_MODES,
            VehicleType::Rover => ROVER_MODES,
            VehicleType::Sub => SUB_MODES,
            VehicleType::Tracker => TRACKER_MODES,
            VehicleType::Blimp => BLIMP_MODES,
            VehicleType::Unknown => &[],
        }
    }

    pub fn mode_name(&self, n: u32) -> String {
        self.modes().iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string()).unwrap_or_else(|| format!("Mode {n}"))
    }
}

const COPTER_MODES: &[(u32, &str)] = &[
    (0, "STABILIZE"),
    (1, "ACRO"),
    (2, "ALT_HOLD"),
    (3, "AUTO"),
    (4, "GUIDED"),
    (5, "LOITER"),
    (6, "RTL"),
    (7, "CIRCLE"),
    (9, "LAND"),
    (11, "DRIFT"),
    (13, "SPORT"),
    (14, "FLIP"),
    (15, "AUTOTUNE"),
    (16, "POSHOLD"),
    (17, "BRAKE"),
    (18, "THROW"),
    (19, "AVOID_ADSB"),
    (20, "GUIDED_NOGPS"),
    (21, "SMART_RTL"),
    (22, "FLOWHOLD"),
    (23, "FOLLOW"),
    (24, "ZIGZAG"),
    (25, "SYSTEMID"),
    (26, "AUTOROTATE"),
    (27, "AUTO_RTL"),
    (28, "TURTLE"),
];
const PLANE_MODES: &[(u32, &str)] = &[
    (0, "MANUAL"),
    (1, "CIRCLE"),
    (2, "STABILIZE"),
    (3, "TRAINING"),
    (4, "ACRO"),
    (5, "FBWA"),
    (6, "FBWB"),
    (7, "CRUISE"),
    (8, "AUTOTUNE"),
    (10, "AUTO"),
    (11, "RTL"),
    (12, "LOITER"),
    (13, "TAKEOFF"),
    (14, "AVOID_ADSB"),
    (15, "GUIDED"),
    (17, "QSTABILIZE"),
    (18, "QHOVER"),
    (19, "QLOITER"),
    (20, "QLAND"),
    (21, "QRTL"),
    (22, "QAUTOTUNE"),
    (23, "QACRO"),
    (16, "INITIALISING"),
    (24, "THERMAL"),
    (25, "LOITER_ALT_QLAND"),
    (26, "AUTOLAND"),
];
const ROVER_MODES: &[(u32, &str)] = &[
    (0, "MANUAL"),
    (1, "ACRO"),
    (3, "STEERING"),
    (4, "HOLD"),
    (5, "LOITER"),
    (6, "FOLLOW"),
    (7, "SIMPLE"),
    (8, "DOCK"),
    (9, "CIRCLE"),
    (10, "AUTO"),
    (11, "RTL"),
    (12, "SMART_RTL"),
    (15, "GUIDED"),
    (16, "INITIALISING"),
];
const SUB_MODES: &[(u32, &str)] = &[
    (0, "STABILIZE"),
    (1, "ACRO"),
    (2, "ALT_HOLD"),
    (3, "AUTO"),
    (4, "GUIDED"),
    (7, "CIRCLE"),
    (9, "SURFACE"),
    (16, "POSHOLD"),
    (19, "MANUAL"),
    (20, "MOTOR_DETECT"),
    (21, "SURFTRAK"),
];
const TRACKER_MODES: &[(u32, &str)] =
    &[(0, "MANUAL"), (1, "STOP"), (2, "SCAN"), (3, "SERVO_TEST"), (4, "GUIDED"), (10, "AUTO"), (16, "INITIALISING")];
const BLIMP_MODES: &[(u32, &str)] = &[(0, "LAND"), (1, "MANUAL"), (2, "VELOCITY"), (3, "LOITER"), (4, "RTL")];

pub fn event_name(id: u32) -> String {
    let name = match id {
        10 => "ARMED",
        11 => "DISARMED",
        15 => "AUTO_ARMED",
        17 => "LAND_COMPLETE_MAYBE",
        18 => "LAND_COMPLETE",
        19 => "LOST_GPS",
        21 => "FLIP_START",
        22 => "FLIP_END",
        25 => "SET_HOME",
        26 => "SET_SIMPLE_ON",
        27 => "SET_SIMPLE_OFF",
        28 => "NOT_LANDED",
        29 => "SET_SUPERSIMPLE_ON",
        30 => "AUTOTUNE_INITIALISED",
        31 => "AUTOTUNE_OFF",
        32 => "AUTOTUNE_RESTART",
        33 => "AUTOTUNE_SUCCESS",
        34 => "AUTOTUNE_FAILED",
        35 => "AUTOTUNE_REACHED_LIMIT",
        36 => "AUTOTUNE_PILOT_TESTING",
        37 => "AUTOTUNE_SAVEDGAINS",
        38 => "SAVE_TRIM",
        39 => "SAVEWP_ADD_WP",
        41 => "FENCE_ENABLE",
        42 => "FENCE_DISABLE",
        43 => "ACRO_TRAINER_OFF",
        44 => "ACRO_TRAINER_LEVELING",
        45 => "ACRO_TRAINER_LIMITED",
        46 => "GRIPPER_GRAB",
        47 => "GRIPPER_RELEASE",
        49 => "PARACHUTE_DISABLED",
        50 => "PARACHUTE_ENABLED",
        51 => "PARACHUTE_RELEASED",
        52 => "LANDING_GEAR_DEPLOYED",
        53 => "LANDING_GEAR_RETRACTED",
        54 => "MOTORS_EMERGENCY_STOPPED",
        55 => "MOTORS_EMERGENCY_STOP_CLEARED",
        56 => "MOTORS_INTERLOCK_DISABLED",
        57 => "MOTORS_INTERLOCK_ENABLED",
        58 => "ROTOR_RUNUP_COMPLETE",
        59 => "ROTOR_SPEED_BELOW_CRITICAL",
        60 => "EKF_ALT_RESET",
        61 => "LAND_CANCELLED_BY_PILOT",
        62 => "EKF_YAW_RESET",
        63 => "AVOIDANCE_ADSB_ENABLE",
        64 => "AVOIDANCE_ADSB_DISABLE",
        65 => "AVOIDANCE_PROXIMITY_ENABLE",
        66 => "AVOIDANCE_PROXIMITY_DISABLE",
        67 => "GPS_PRIMARY_CHANGED",
        71 => "ZIGZAG_STORE_A",
        72 => "ZIGZAG_STORE_B",
        73 => "LAND_REPO_ACTIVE",
        74 => "STANDBY_ENABLE",
        75 => "STANDBY_DISABLE",
        76 => "FENCE_FLOOR_ENABLE",
        77 => "FENCE_FLOOR_DISABLE",
        78 => "EK3_SOURCES_SET_TO_PRIMARY",
        79 => "EK3_SOURCES_SET_TO_SECONDARY",
        80 => "EK3_SOURCES_SET_TO_TERTIARY",
        85 => "AIRSPEED_PRIMARY_CHANGED",
        90 => "SURFACED",
        91 => "NOT_SURFACED",
        92 => "BOTTOM_REACHED",
        93 => "NOT_BOTTOM_REACHED",
        _ => return format!("EVENT {id}"),
    };
    name.to_string()
}

pub fn subsystem_name(s: u32) -> &'static str {
    match s {
        1 => "MAIN",
        2 => "RADIO",
        3 => "COMPASS",
        4 => "OPTFLOW",
        5 => "FAILSAFE_RADIO",
        6 => "FAILSAFE_BATT",
        7 => "FAILSAFE_GPS",
        8 => "FAILSAFE_GCS",
        9 => "FAILSAFE_FENCE",
        10 => "FLIGHT_MODE",
        11 => "GPS",
        12 => "CRASH_CHECK",
        13 => "FLIP",
        14 => "AUTOTUNE",
        15 => "PARACHUTES",
        16 => "EKFCHECK",
        17 => "FAILSAFE_EKFINAV",
        18 => "BARO",
        19 => "CPU",
        20 => "FAILSAFE_ADSB",
        21 => "TERRAIN",
        22 => "NAVIGATION",
        23 => "FAILSAFE_TERRAIN",
        24 => "EKF_PRIMARY",
        25 => "THRUST_LOSS_CHECK",
        26 => "FAILSAFE_SENSORS",
        27 => "FAILSAFE_LEAK",
        28 => "PILOT_INPUT",
        29 => "FAILSAFE_VIBE",
        30 => "INTERNAL_ERROR",
        31 => "FAILSAFE_DEADRECKON",
        _ => "UNKNOWN",
    }
}

/// Whether an `ERR` row reports an error cleared: code 0, except where the code is a
/// value (FLIGHT_MODE: the mode it failed to enter; EKF_PRIMARY: the new primary lane).
pub fn error_cleared(subsys: u32, code: u32) -> bool {
    code == 0 && !matches!(subsys, 10 | 24)
}

/// An `ERR` row in words. `vehicle` names the mode a FLIGHT_MODE error failed to enter.
pub fn error_desc(subsys: u32, code: u32, vehicle: VehicleType) -> String {
    let name = subsystem_name(subsys);
    match subsys {
        10 => return format!("{name}: failed to set mode {}", vehicle.mode_name(code)),
        24 => return format!("{name}: primary changed to lane {code}"),
        _ => {}
    }
    let detail = match (subsys, code) {
        (_, 0) if (5..=9).contains(&subsys) || matches!(subsys, 17 | 20 | 23 | 26 | 27 | 29 | 31) => "resolved",
        (_, 0) => "errors resolved",
        (5..=9 | 17 | 20 | 23 | 26 | 27 | 29 | 31, 1) => "occurred",
        (2, 2) => "late frame",
        (3, 1) => "failed to initialize",
        (3, 4) => "unhealthy",
        (11, 2) => "glitch",
        (12, 1) => "crash",
        (12, 2) => "loss of control",
        (16, 2) => "bad variance",
        (18, 2) => "glitch",
        (18, 3) => "bad depth",
        (21, 2) => "missing terrain data",
        (22, 2) => "failed to set destination",
        (22, 3) => "RTL restarted",
        (22, 4) => "circle init failed",
        (22, 5) => "destination outside fence",
        (22, 6) => "RTL missing rangefinder",
        (25, 1) => "thrust loss",
        (28, 2) => "throttle disarm",
        _ => "",
    };
    if detail.is_empty() {
        format!("{name}: code {code}")
    } else {
        format!("{name}: {detail}")
    }
}

/// MAV_CMD names for mission display.
pub fn mav_cmd_name(cmd: u32) -> String {
    let s = match cmd {
        16 => "WAYPOINT",
        17 => "LOITER_UNLIM",
        18 => "LOITER_TURNS",
        19 => "LOITER_TIME",
        20 => "RETURN_TO_LAUNCH",
        21 => "LAND",
        22 => "TAKEOFF",
        30 => "CONTINUE_AND_CHANGE_ALT",
        31 => "LOITER_TO_ALT",
        82 => "SPLINE_WAYPOINT",
        84 => "VTOL_TAKEOFF",
        85 => "VTOL_LAND",
        92 => "GUIDED_ENABLE",
        93 => "DELAY",
        94 => "PAYLOAD_PLACE",
        112 => "CONDITION_DELAY",
        113 => "CONDITION_CHANGE_ALT",
        114 => "CONDITION_DISTANCE",
        115 => "CONDITION_YAW",
        177 => "DO_JUMP",
        178 => "DO_CHANGE_SPEED",
        179 => "DO_SET_HOME",
        181 => "DO_SET_RELAY",
        183 => "DO_SET_SERVO",
        189 => "DO_LAND_START",
        201 => "DO_SET_ROI",
        203 => "DO_DIGICAM_CONTROL",
        205 => "DO_MOUNT_CONTROL",
        206 => "DO_SET_CAM_TRIGG_DIST",
        211 => "DO_GRIPPER",
        _ => return format!("CMD {cmd}"),
    };
    s.to_string()
}

/// A stable color index per flight mode name, for mode bands and track coloring.
pub fn mode_color_index(name: &str) -> usize {
    let mut h: u32 = 2166136261;
    for b in name.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    h as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vehicles_from_firmware_strings() {
        for (s, v) in [
            ("ArduCopter V4.5.0 (abc)", VehicleType::Copter),
            ("APM:Copter V3.2.1", VehicleType::Copter),
            ("  ArduPlane V4.4.0", VehicleType::Plane),
            ("ArduRover V4.8.0-dev", VehicleType::Rover),
            ("APMrover2 V3.1.0", VehicleType::Rover),
            ("ArduSub V4.1.0", VehicleType::Sub),
            ("AntennaTracker V4.0", VehicleType::Tracker),
            ("Blimp V4.4", VehicleType::Blimp),
            ("PX4 v1.14", VehicleType::Unknown),
        ] {
            assert_eq!(VehicleType::from_firmware_string(s), v, "{s}");
        }
    }

    #[test]
    fn error_codes_that_are_values() {
        // FLIGHT_MODE 0: failed to enter mode 0, not "resolved".
        assert!(!error_cleared(10, 0));
        assert_eq!(error_desc(10, 0, VehicleType::Copter), "FLIGHT_MODE: failed to set mode STABILIZE");
        assert!(!error_cleared(24, 0));
        assert_eq!(error_desc(24, 0, VehicleType::Copter), "EKF_PRIMARY: primary changed to lane 0");
        assert!(error_cleared(11, 0));
        assert_eq!(error_desc(11, 0, VehicleType::Copter), "GPS: errors resolved");
    }
}
