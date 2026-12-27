//! DroneCAN devices in a DataFlash log: each node the autopilot saw, from `CAND` (its name,
//! firmware and unique ID, logged once per node) and `CANH` (its heartbeat, about once a
//! second), with what the parameters use it for.
//!
//! As ArduPilot's `AP_DroneCAN_DNA_Server` logs them. A driver is numbered from 1 here, as
//! the `CAN_D1_` parameters are; the log numbers it from 0.

use logcore::Log;

/// One node: the devices that answered with its ID on one driver.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// The driver (from 1), or `None` in a log from before `CAND` and `CANH` had one.
    pub driver: Option<u8>,
    pub id: u8,
    /// What the node said it is (`CAND`): more than one when devices shared the ID, or one
    /// was swapped for another; none when only its heartbeat was logged.
    pub info: Vec<NodeInfo>,
    /// Its heartbeat (`CANH`), if logged.
    pub status: Option<Status>,
    /// What the parameters use the node for: a sensor's ID, or a GPS's node.
    pub uses: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeInfo {
    pub name: String,
    /// Firmware version, as major.minor.
    pub version: String,
    /// The firmware's git commit (AP_Periph puts the hash here), if not 0.
    pub commit: Option<u32>,
    /// The 16-byte unique ID in hex, as the node sends it. `None` when the log keeps only
    /// text (its 64-bit halves rounded).
    pub uid: Option<String>,
    /// When it was logged.
    pub time: f64,
}

/// A node's heartbeats: the worst health and the modes it reported, and its restarts.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// Worst health reported (0 OK, 1 warning, 2 error, 3 critical), first at `health_time`.
    pub health: u8,
    pub health_time: f64,
    /// Each mode other than operational the node reported, with when it first did.
    pub modes: Vec<(u8, f64)>,
    /// When the node's uptime went back: it restarted.
    pub restarts: Vec<f64>,
}

/// A health value's name (`uavcan.protocol.NodeStatus`).
pub fn health_name(h: u8) -> &'static str {
    match h {
        0 => "OK",
        1 => "Warning",
        2 => "Error",
        3 => "Critical",
        _ => "Unknown",
    }
}

/// A mode value's name (`uavcan.protocol.NodeStatus`).
pub fn mode_name(m: u8) -> String {
    match m {
        0 => "Operational".into(),
        1 => "Initialization".into(),
        2 => "Maintenance".into(),
        3 => "Software update".into(),
        7 => "Offline".into(),
        m => format!("Mode {m}"),
    }
}

/// The nodes in `log`, by driver and ID.
pub fn nodes(log: &Log) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::new();
    fn node(out: &mut Vec<Node>, driver: Option<u8>, id: u8) -> &mut Node {
        let i = match out.iter().position(|n| n.driver == driver && n.id == id) {
            Some(i) => i,
            None => {
                out.push(Node { driver, id, info: Vec::new(), status: None, uses: Vec::new() });
                out.len() - 1
            }
        };
        &mut out[i]
    }
    // An instance message: one table per node.
    for t in log.messages.values().filter(|t| t.base == "CAND") {
        let (Some(ids), Some(names)) = (t.num("NodeId"), t.str("Name")) else { continue };
        let drivers = t.num("Driver");
        let num = |f: &str, i: usize| t.num_at(f, i).unwrap_or(0.0);
        let (uid1, uid2) = (t.bytes("UID1"), t.bytes("UID2"));
        for i in 0..t.len() {
            let driver = drivers.as_ref().map(|d| d[i] as u8 + 1);
            let uid = match (&uid1, &uid2) {
                (Some(a), Some(b)) if a[i].len() == 8 && b[i].len() == 8 => {
                    Some(a[i].iter().chain(&b[i]).map(|x| format!("{x:02X}")).collect())
                }
                _ => None,
            };
            let commit = num("Version", i) as u32;
            let info = NodeInfo {
                name: names[i].clone(),
                version: format!("{}.{}", num("Major", i), num("Minor", i)),
                commit: (commit != 0).then_some(commit),
                uid,
                time: t.time[i],
            };
            let n = node(&mut out, driver, ids[i] as u8);
            let same = |a: &NodeInfo| {
                (&a.name, &a.version, a.commit, &a.uid) == (&info.name, &info.version, info.commit, &info.uid)
            };
            if !n.info.iter().any(same) {
                n.info.push(info);
            }
        }
    }
    for t in log.messages.values().filter(|t| t.base == "CANH") {
        let (Some(ids), Some(health), Some(mode), Some(up)) =
            (t.num("NodeId"), t.num("Health"), t.num("Mode"), t.num("UpTime"))
        else {
            continue;
        };
        let drivers = t.num("Driver");
        for i in 0..t.len() {
            let driver = drivers.as_ref().map(|d| d[i] as u8 + 1);
            let n = node(&mut out, driver, ids[i] as u8);
            let (h, m, time) = (health[i] as u8, mode[i] as u8, t.time[i]);
            let s = n.status.get_or_insert(Status {
                health: h,
                health_time: time,
                modes: Vec::new(),
                restarts: Vec::new(),
            });
            if h > s.health {
                (s.health, s.health_time) = (h, time);
            }
            if m != 0 && !s.modes.iter().any(|&(x, _)| x == m) {
                s.modes.push((m, time));
            }
            // The row before for this node: the table holds every node's rows in time order.
            let prev = (0..i).rev().find(|&j| ids[j] == ids[i] && drivers.as_ref().is_none_or(|d| d[j] == d[i]));
            if prev.is_some_and(|j| up[i] < up[j]) {
                s.restarts.push(time);
            }
        }
    }
    add_uses(log, &mut out);
    out.sort_by_key(|n| (n.driver, n.id));
    out
}

/// What the parameters use each node for. A sensor's ID (`COMPASS_DEV_ID` and the like)
/// names its driver and node; a GPS's node ID (`GPS1_CAN_NODEID`) names only the node, so
/// it goes to every node with that ID.
fn add_uses(log: &Log, nodes: &mut [Node]) {
    for s in crate::diagnostics::sensors(log).iter().filter(|s| s.bus_type == "DroneCAN") {
        let use_ = format!("{} ({})", s.role, s.param);
        for n in nodes.iter_mut().filter(|n| n.id == s.address && n.driver.is_none_or(|d| d == s.bus + 1)) {
            n.uses.push(use_.clone());
        }
    }
    for (gps, id) in gps_nodes(log) {
        for n in nodes.iter_mut().filter(|n| n.id == id) {
            n.uses.push(format!("GPS {gps}"));
        }
    }
}

/// Each DroneCAN GPS (from 1) and the node it was found on: `GPS1_CAN_NODEID` (4.6 and
/// later) or `GPS_CAN_NODEID1`, for a GPS whose type is DroneCAN (9, or 22 and 23 for
/// moving baseline).
fn gps_nodes(log: &Log) -> Vec<(usize, u8)> {
    let p = |name: &str| log.params.get(name).map(|p| p.value);
    let mut out = Vec::new();
    for i in 1..=2 {
        let sfx = if i == 1 { String::new() } else { i.to_string() };
        let (ty, id) = match p(&format!("GPS{i}_TYPE")) {
            Some(ty) => (ty, p(&format!("GPS{i}_CAN_NODEID"))),
            None => (p(&format!("GPS_TYPE{sfx}")).unwrap_or(0.0), p(&format!("GPS_CAN_NODEID{i}"))),
        };
        if let (true, Some(id)) = ([9, 22, 23].contains(&(ty as i32)), id) {
            if id > 0.0 {
                out.push((i, id as u8));
            }
        }
    }
    out
}

/// The name a node gave, for a sensor: the node with that driver (from 1) and ID, with one
/// name.
pub fn node_name(nodes: &[Node], driver: u8, id: u8) -> Option<&str> {
    let n = nodes.iter().find(|n| n.id == id && n.driver.is_none_or(|d| d == driver))?;
    match n.info.as_slice() {
        [one] => Some(&one.name),
        _ => None,
    }
}

/// A driver set up for DroneCAN (`CAN_Dn_PROTOCOL` 1, on a port by `CAN_Pm_DRIVER`), with
/// the outputs it sends.
struct Driver {
    n: u8,
    esc: u32,
    esc_offset: i32,
    servo: u32,
    himark: bool,
}

fn drivers(log: &Log) -> Vec<Driver> {
    let p = |name: String| log.params.get(&name).map(|p| p.value);
    (1..=3u8)
        .filter(|&n| (1..=3).any(|port| p(format!("CAN_P{port}_DRIVER")) == Some(n as f64)))
        .filter(|&n| p(format!("CAN_D{n}_PROTOCOL")) == Some(1.0))
        .map(|n| Driver {
            n,
            esc: p(format!("CAN_D{n}_UC_ESC_BM")).unwrap_or(0.0) as u32,
            esc_offset: p(format!("CAN_D{n}_UC_ESC_OF")).unwrap_or(0.0) as i32,
            servo: p(format!("CAN_D{n}_UC_SRV_BM")).unwrap_or(0.0) as u32,
            himark: (p(format!("CAN_D{n}_UC_OPTION")).unwrap_or(0.0) as u32) & (1 << 6) != 0,
        })
        .collect()
}

/// How servo output `ch` (from 1) goes out over DroneCAN, as `AP_DroneCAN` sends it: an ESC
/// command at index `ch - 1 - CAN_Dn_UC_ESC_OF` (up to 20 of them), and an actuator
/// command with ID `ch` (or, with the Himark option, a Himark servo at index `ch - 1`, for
/// the first 17). A GPIO output (function -1) is never sent.
pub fn output_routes(log: &Log, ch: usize, function: i32) -> Vec<String> {
    let mut out = Vec::new();
    if function < 0 || ch == 0 || ch > 32 {
        return out;
    }
    let bit = 1u32 << (ch - 1);
    for d in drivers(log) {
        let esc_index = ch as i32 - 1 - d.esc_offset.clamp(0, 32);
        if d.esc & bit != 0 && (0..20).contains(&esc_index) {
            out.push(format!("Driver {} ESC {esc_index}", d.n));
        }
        if d.servo & bit != 0 {
            if !d.himark {
                out.push(format!("Driver {} actuator {ch}", d.n));
            } else if ch <= 17 {
                out.push(format!("Driver {} Himark servo {}", d.n, ch - 1));
            }
        }
    }
    out
}

/// A serial port on a DroneCAN node (`CAN_Dn_UC_Sm_`), with `CAN_Dn_UC_SER_EN` set: the
/// autopilot's port that sends through the node's own `SERIAL<index>`.
#[derive(Clone, Debug, PartialEq)]
pub struct SerialPort {
    pub driver: u8,
    pub port: u8,
    pub protocol: i32,
    pub baud: i32,
    pub node: u8,
    /// The node's own serial port index.
    pub index: i32,
}

pub fn serial_ports(log: &Log) -> Vec<SerialPort> {
    let p = |name: String| log.params.get(&name).map(|p| p.value);
    let mut out = Vec::new();
    for d in 1..=2u8 {
        if p(format!("CAN_D{d}_UC_SER_EN")).unwrap_or(0.0) == 0.0 {
            continue;
        }
        for port in 1..=3u8 {
            let pre = format!("CAN_D{d}_UC_S{port}_");
            let get = |f: &str, d: f64| p(format!("{pre}{f}")).unwrap_or(d) as i32;
            let (protocol, node, index) = (get("PRO", -1.0), get("NOD", 0.0), get("IDX", -1.0));
            // As AP_DroneCAN_Serial opens them: a node and its port set.
            if protocol <= 0 || node <= 0 || index < 0 {
                continue;
            }
            out.push(SerialPort { driver: d, port, protocol, baud: get("BD", 57600.0), node: node as u8, index });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta, LogFormat, MsgTable, Param};

    fn table(name: &str, fields: &[(&str, Column)], time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.split('[').next().unwrap_or(name).into(),
            instance: None,
            fields: fields.iter().map(|(n, _)| FieldMeta { name: (*n).into(), ..Default::default() }).collect(),
            columns: fields.iter().map(|(_, c)| c.clone()).collect(),
            time,
        }
    }

    fn set(log: &mut Log, name: &str, value: f64) {
        log.params.insert(name.into(), Param { name: name.into(), value, default: None, history: vec![] });
    }

    fn num(v: &[f64]) -> Column {
        Column::Num(v.to_vec())
    }

    /// A log with node 125 on driver 1 (a GPS and compass, logged twice) and node 10 heard
    /// only by its heartbeat, which warns and restarts.
    fn can_log() -> Log {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "CAND[125]".into(),
            table(
                "CAND[125]",
                &[
                    ("Driver", num(&[0.0, 0.0])),
                    ("NodeId", num(&[125.0, 125.0])),
                    ("Name", Column::Str(vec!["org.ardupilot.Here".into(); 2])),
                    ("Major", num(&[1.0, 1.0])),
                    ("Minor", num(&[8.0, 8.0])),
                    ("Version", num(&[0x93c5b4e3u32 as f64; 2])),
                ],
                vec![5.0, 6.0],
            ),
        );
        log.messages.insert(
            "CANH".into(),
            table(
                "CANH",
                &[
                    ("Driver", num(&[0.0; 5])),
                    ("NodeId", num(&[10.0, 125.0, 10.0, 10.0, 10.0])),
                    ("UpTime", num(&[50.0, 7.0, 51.0, 1.0, 2.0])),
                    ("Health", num(&[0.0, 0.0, 1.0, 0.0, 2.0])),
                    ("Mode", num(&[0.0, 0.0, 0.0, 1.0, 0.0])),
                ],
                vec![1.0, 1.5, 2.0, 3.0, 4.0],
            ),
        );
        set(&mut log, "GPS1_TYPE", 9.0);
        set(&mut log, "GPS1_CAN_NODEID", 125.0);
        // DroneCAN, driver 0, node 125, sensor 1.
        set(&mut log, "COMPASS_DEV_ID", (3 | (125 << 8) | (1 << 16)) as f64);
        log
    }

    #[test]
    fn nodes_from_info_and_heartbeat() {
        let n = nodes(&can_log());
        assert_eq!(n.iter().map(|n| (n.driver, n.id)).collect::<Vec<_>>(), [(Some(1), 10), (Some(1), 125)]);

        // Heard only: no name; the worst health first seen, its mode, and the uptime going back.
        assert!(n[0].info.is_empty());
        let s = n[0].status.as_ref().unwrap();
        assert_eq!((s.health, s.health_time), (2, 4.0));
        assert_eq!(s.modes, [(1, 3.0)]);
        assert_eq!(s.restarts, [3.0]);

        // Logged twice the same: one row. No bytes in a table built here: no unique ID.
        let here = &n[1];
        assert_eq!(here.info.len(), 1);
        let i = &here.info[0];
        assert_eq!(
            (i.name.as_str(), i.version.as_str(), i.commit, i.uid.as_deref()),
            ("org.ardupilot.Here", "1.8", Some(0x93c5b4e3), None)
        );
        assert_eq!(here.status.as_ref().map(|s| s.health), Some(0));
        assert_eq!(here.uses, ["Compass (COMPASS_DEV_ID)", "GPS 1"]);
        assert_eq!(node_name(&n, 1, 125), Some("org.ardupilot.Here"));
        assert_eq!(node_name(&n, 2, 125), None);
        assert_eq!(node_name(&n, 1, 10), None);
    }

    #[test]
    fn sensors_are_named_by_their_node() {
        let r = crate::diagnostics::analyze(&can_log());
        let compass = r.sensors.iter().find(|s| s.param == "COMPASS_DEV_ID").unwrap();
        assert_eq!(compass.chip, "org.ardupilot.Here");
    }

    /// An older log: CAND without a driver, matched to the sensor on any driver.
    #[test]
    fn info_without_a_driver() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "CAND".into(),
            table(
                "CAND",
                &[
                    ("NodeId", num(&[125.0])),
                    ("Name", Column::Str(vec!["com.cubepilot.here3+".into()])),
                    ("Major", num(&[1.0])),
                    ("Minor", num(&[3.0])),
                    ("Version", num(&[0.0])),
                ],
                vec![5.0],
            ),
        );
        set(&mut log, "COMPASS_DEV_ID", (3 | (1 << 3) | (125 << 8) | (1 << 16)) as f64);
        let n = nodes(&log);
        assert_eq!((n[0].driver, n[0].info[0].commit), (None, None));
        assert_eq!(n[0].uses, ["Compass (COMPASS_DEV_ID)"]);
        assert_eq!(node_name(&n, 2, 125), Some("com.cubepilot.here3+"));
    }

    /// As AP_DroneCAN sends them: ESC index from the offset, at most 20; the actuator ID is
    /// the output; Himark servos from 0, the first 17 only; nothing for an unassigned driver.
    #[test]
    fn outputs_over_can() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        for (k, v) in [
            ("CAN_P1_DRIVER", 1.0),
            ("CAN_D1_PROTOCOL", 1.0),
            ("CAN_D1_UC_ESC_BM", 0b1111_0000 as f64),
            ("CAN_D1_UC_ESC_OF", 4.0),
            ("CAN_D1_UC_SRV_BM", (1u32 << 17 | 1 << 4) as f64),
            ("CAN_P2_DRIVER", 2.0),
            ("CAN_D2_PROTOCOL", 1.0),
            ("CAN_D2_UC_SRV_BM", (1u32 << 17 | 1 << 16) as f64),
            ("CAN_D2_UC_OPTION", 64.0),
            ("CAN_D3_PROTOCOL", 1.0),
            ("CAN_D3_UC_ESC_BM", 1.0),
        ] {
            set(&mut log, k, v);
        }
        assert_eq!(output_routes(&log, 5, 33), ["Driver 1 ESC 0", "Driver 1 actuator 5"]);
        assert_eq!(output_routes(&log, 8, 36), ["Driver 1 ESC 3"]);
        assert!(output_routes(&log, 4, 4).is_empty());
        assert!(output_routes(&log, 5, -1).is_empty());
        assert_eq!(output_routes(&log, 17, 4), ["Driver 2 Himark servo 16"]);
        assert_eq!(output_routes(&log, 18, 4), ["Driver 1 actuator 18"]);
        assert!(output_routes(&log, 1, 33).is_empty());
    }

    #[test]
    fn serial_ports_on_nodes() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        for (k, v) in [
            ("CAN_D1_UC_SER_EN", 1.0),
            ("CAN_D1_UC_S1_PRO", 5.0),
            ("CAN_D1_UC_S1_NOD", 124.0),
            ("CAN_D1_UC_S1_IDX", 1.0),
            ("CAN_D1_UC_S1_BD", 115.0),
            // No node: not opened.
            ("CAN_D1_UC_S2_PRO", 2.0),
            ("CAN_D1_UC_S2_IDX", 0.0),
            // Serial off on driver 2.
            ("CAN_D2_UC_S1_PRO", 5.0),
            ("CAN_D2_UC_S1_NOD", 124.0),
            ("CAN_D2_UC_S1_IDX", 1.0),
        ] {
            set(&mut log, k, v);
        }
        let r = crate::diagnostics::analyze(&log);
        let p: Vec<_> = r.serials.iter().map(|s| (s.port.as_str(), s.protocol.as_str(), s.baud.as_str())).collect();
        assert_eq!(p, [("CAN_D1_UC_S1", "GPS, via node 124's SERIAL1", "115200")]);
    }
}
