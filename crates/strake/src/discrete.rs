//! Names for discrete log values: GPS fix type, mode and arming reasons, EKF status
//! flags and so on.
//!
//! DataFlash tables come from ArduPilot's log metadata (`LogMessages.xml`, generated from
//! the `@FieldValueEnum` / `@FieldBitmaskEnum` notes in its source). A copy is bundled and
//! can be refreshed from autotest.ardupilot.org. Telemetry logs carry their names in the
//! MAVLink definitions instead (`Log::enums`). Flight-mode numbers use the vehicle's modes.

use logcore::{EnumTable, EnumValue, FieldEnums, Log, LogFormat, VehicleType};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const BUNDLED: &str = include_str!("../data/log_enums.xml");
/// Descriptions and units of every message and field (`gen_log_docs.py`).
const BUNDLED_DOCS: &str = include_str!("../data/log_docs.tsv");

/// What ArduPilot's log metadata says about a message or field.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct FieldDoc {
    pub units: String,
    pub text: String,
}

/// Docs by (message, field; empty for the message itself): the text most vehicles share,
/// and the vehicles that document it differently.
type DocMap = HashMap<(String, String), Vec<(Option<Vec<VehicleType>>, FieldDoc)>>;

fn parse_docs_tsv(tsv: &str) -> DocMap {
    let mut out = DocMap::new();
    for line in tsv.lines().filter(|l| !l.starts_with('#')) {
        let mut it = line.splitn(5, '\t');
        let (Some(who), Some(msg), Some(field), Some(units), Some(text)) =
            (it.next(), it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        let vehicles = (who != "*").then(|| who.split(',').map(vehicle_of).collect());
        out.entry((msg.to_string(), field.to_string()))
            .or_default()
            .push((vehicles, FieldDoc { units: units.to_string(), text: text.to_string() }));
    }
    out
}

/// The descriptions in one vehicle's `LogMessages.xml`.
pub fn parse_docs_xml(xml: &str) -> HashMap<(String, String), FieldDoc> {
    let mut out = HashMap::new();
    let Ok(doc) = roxmltree::Document::parse(xml) else { return out };
    let clean = |t: Option<&str>| t.unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    let desc = |n: roxmltree::Node| clean(n.children().find(|c| c.has_tag_name("description")).and_then(|c| c.text()));
    for msg in doc.descendants().filter(|n| n.has_tag_name("logformat")) {
        let Some(mname) = msg.attribute("name") else { continue };
        out.insert((mname.to_string(), String::new()), FieldDoc { units: String::new(), text: desc(msg) });
        for f in msg.descendants().filter(|n| n.has_tag_name("field")) {
            let Some(fname) = f.attribute("name") else { continue };
            let d = FieldDoc { units: clean(f.attribute("units")), text: desc(f) };
            out.insert((mname.to_string(), fname.to_string()), d);
        }
    }
    out
}
const BASE_URL: &str = "https://autotest.ardupilot.org/LogMessages";
/// Directory names under `BASE_URL`; each holds a `LogMessages.xml`.
pub const VEHICLES: &[&str] = &["Copter", "Plane", "Rover", "Sub", "Tracker", "Blimp"];
const FETCHED_FILE: &str = "fetched";

/// Parse the enum and bitmask tables out of a `LogMessages.xml`.
pub fn parse_logmessages(xml: &str) -> FieldEnums {
    let mut out = FieldEnums::new();
    let Ok(doc) = roxmltree::Document::parse(xml) else { return out };
    for msg in doc.descendants().filter(|n| n.has_tag_name("logformat")) {
        let Some(mname) = msg.attribute("name") else { continue };
        for f in msg.descendants().filter(|n| n.has_tag_name("field")) {
            let Some(fname) = f.attribute("name") else { continue };
            let Some(e) = f.children().find(|c| c.has_tag_name("enum") || c.has_tag_name("bitmask")) else {
                continue;
            };
            let text = |n: roxmltree::Node, tag: &str| {
                n.children().find(|c| c.has_tag_name(tag)).and_then(|c| c.text()).map(|t| t.trim().to_string())
            };
            let values: Vec<EnumValue> = e
                .children()
                .filter(|c| c.has_tag_name("element") || c.has_tag_name("bit"))
                .filter_map(|c| {
                    let value = logcore::parse_enum_value(&text(c, "value")?)?;
                    Some(EnumValue {
                        value,
                        name: c.attribute("name")?.to_string(),
                        description: text(c, "description").unwrap_or_default(),
                    })
                })
                .collect();
            if values.is_empty() {
                continue;
            }
            let t = EnumTable::new(e.attribute("name").unwrap_or(fname), e.has_tag_name("bitmask"), values);
            out.insert((mname.to_string(), fname.to_string()), Arc::new(t));
        }
    }
    out
}

pub fn download_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "ardupilot-tools", "strake").map(|d| d.data_dir().join("logmessages"))
}

#[derive(Clone, Debug, PartialEq)]
pub enum TableSource {
    Bundled,
    /// Downloaded on this date (YYYY-MM-DD).
    Downloaded(String),
}

pub struct LogEnums {
    /// Every vehicle's tables together (the bundled set, then the downloaded ones): used
    /// when the log's vehicle has no table for a field.
    fields: FieldEnums,
    /// Each vehicle's own downloaded tables, consulted first: vehicles name some values
    /// differently, and in `fields` the last vehicle read would win.
    per_vehicle: HashMap<VehicleType, FieldEnums>,
    modes: HashMap<VehicleType, Arc<EnumTable>>,
    /// Descriptions: the bundled set, and each vehicle's downloaded one (consulted first).
    docs: DocMap,
    per_vehicle_docs: HashMap<VehicleType, HashMap<(String, String), FieldDoc>>,
    pub source: TableSource,
}

impl LogEnums {
    /// The bundled tables, overlaid with a downloaded set if there is one.
    pub fn load() -> LogEnums {
        let mut per_vehicle = HashMap::new();
        let mut per_vehicle_docs = HashMap::new();
        let mut source = TableSource::Bundled;
        if let Some(dir) = download_dir() {
            if let Ok(date) = std::fs::read_to_string(dir.join(FETCHED_FILE)) {
                for v in VEHICLES {
                    if let Ok(xml) = std::fs::read_to_string(dir.join(format!("{v}.xml"))) {
                        let got = parse_logmessages(&xml);
                        if !got.is_empty() {
                            per_vehicle.insert(vehicle_of(v), got);
                            per_vehicle_docs.insert(vehicle_of(v), parse_docs_xml(&xml));
                        }
                    }
                }
                // Only if the files are really there: a lone date says nothing.
                if !per_vehicle.is_empty() {
                    source = TableSource::Downloaded(date.trim().to_string());
                }
            }
        }
        let mut e = LogEnums::with_tables(per_vehicle, source);
        e.per_vehicle_docs = per_vehicle_docs;
        e
    }

    /// The bundled tables plus each vehicle's downloaded ones.
    fn with_tables(per_vehicle: HashMap<VehicleType, FieldEnums>, source: TableSource) -> LogEnums {
        let mut fields = parse_logmessages(BUNDLED);
        for v in VEHICLES {
            if let Some(t) = per_vehicle.get(&vehicle_of(v)) {
                fields.extend(t.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        let mut e = LogEnums::with_fields(fields, source);
        e.per_vehicle = per_vehicle;
        e
    }

    /// The bundled tables alone (no downloaded set): for tests and tools that must not
    /// depend on what was downloaded.
    pub fn bundled() -> LogEnums {
        LogEnums::with_fields(parse_logmessages(BUNDLED), TableSource::Bundled)
    }

    /// An event as shown: an arm or disarm event names its method from the log value names
    /// (`ARMED (method 1)` → `ARMED (MAVLINK)`), an unnamed one keeping its number. Named
    /// when shown rather than at load, so refreshed names reach logs already open.
    pub fn event_desc<'a>(&self, log: &Log, e: &'a logcore::Event) -> std::borrow::Cow<'a, str> {
        use std::borrow::Cow;
        const AT: &str = " (method ";
        if !matches!(e.kind, logcore::EventKind::Arm | logcore::EventKind::Disarm) {
            return Cow::Borrowed(&e.desc);
        }
        let Some(start) = e.desc.find(AT) else { return Cow::Borrowed(&e.desc) };
        let rest = &e.desc[start + AT.len()..];
        let Some(end) = rest.find(')') else { return Cow::Borrowed(&e.desc) };
        let name = rest[..end].parse::<f64>().ok().and_then(|v| self.field(log, "ARM", "Method")?.label(v));
        match name {
            Some(name) => Cow::Owned(format!("{} ({name}){}", &e.desc[..start], &rest[end + 1..])),
            None => Cow::Borrowed(&e.desc),
        }
    }

    fn with_fields(fields: FieldEnums, source: TableSource) -> LogEnums {
        let all = [
            VehicleType::Copter,
            VehicleType::Plane,
            VehicleType::Rover,
            VehicleType::Sub,
            VehicleType::Tracker,
            VehicleType::Blimp,
        ];
        let modes = all
            .into_iter()
            .map(|v| (v, Arc::new(EnumTable::from_pairs(format!("{} flight mode", v.label()), v.modes()))))
            .collect();
        LogEnums {
            fields,
            per_vehicle: HashMap::new(),
            modes,
            docs: parse_docs_tsv(BUNDLED_DOCS),
            per_vehicle_docs: HashMap::new(),
            source,
        }
    }

    pub fn field_count(&self) -> usize {
        self.fields.len()
    }

    /// The table for a field of `log`, given its message (as written in an expression,
    /// e.g. `GPS[1]`) and field name.
    pub fn field(&self, log: &Log, msg: &str, field: &str) -> Option<Arc<EnumTable>> {
        // Canonical names: `GPS[1]` → `GPS`, and the field as logged (expressions accept
        // `GPS.status` for `GPS.Status`).
        let table = log.table(msg);
        let base = table.map(|t| t.base.as_str()).unwrap_or(msg);
        let field = table.and_then(|t| t.field_index(field)).map_or(field, |i| table.unwrap().fields[i].name.as_str());
        let key = (base.to_string(), field.to_string());
        if let Some(t) = log.enums.get(&key) {
            return Some(t.clone());
        }
        if log.format == LogFormat::Tlog {
            return None;
        }
        if base == "MODE" && matches!(field, "Mode" | "ModeNum") {
            return self.modes.get(&log.vehicle).cloned();
        }
        self.per_vehicle.get(&log.vehicle).and_then(|t| t.get(&key)).or_else(|| self.fields.get(&key)).cloned()
    }

    /// What the log metadata says about a message (`field` empty) or one of its fields, given
    /// the message as written in an expression (`GPS[1]`).
    pub fn doc(&self, log: &Log, msg: &str, field: &str) -> Option<FieldDoc> {
        let table = log.table(msg);
        let base = table.map(|t| t.base.as_str()).unwrap_or(msg);
        let field = match table.and_then(|t| t.field_index(field).map(|i| (t, i))) {
            Some((t, i)) if !field.is_empty() => t.fields[i].name.as_str(),
            _ => field,
        };
        let key = (base.to_string(), field.to_string());
        if let Some(text) = log.docs.get(&key) {
            return Some(FieldDoc { units: String::new(), text: text.clone() });
        }
        if log.format == LogFormat::Tlog {
            return None;
        }
        if let Some(d) = self.per_vehicle_docs.get(&log.vehicle).and_then(|t| t.get(&key)) {
            return Some(d.clone());
        }
        let entries = self.docs.get(&key)?;
        entries
            .iter()
            .find(|(vs, _)| vs.as_ref().is_some_and(|vs| vs.contains(&log.vehicle)))
            .or_else(|| entries.iter().find(|(vs, _)| vs.is_none()))
            .or(entries.first())
            .map(|(_, d)| d.clone())
    }

    /// The table for a series, if its expression is a single field with named values.
    /// Anything computed from a field (`GPS.Status * 2`) is just a number.
    pub fn for_expr(&self, log: &Log, expr: &str) -> Option<Arc<EnumTable>> {
        match crate::custom::parse(expr).ok()? {
            expr::Expr::Field(msg, field) => self.field(log, &msg, &field),
            _ => None,
        }
    }
}

/// The vehicle a `VEHICLES` directory is for.
fn vehicle_of(dir: &str) -> VehicleType {
    match dir {
        "Copter" => VehicleType::Copter,
        "Plane" => VehicleType::Plane,
        "Rover" => VehicleType::Rover,
        "Sub" => VehicleType::Sub,
        "Tracker" => VehicleType::Tracker,
        "Blimp" => VehicleType::Blimp,
        _ => VehicleType::Unknown,
    }
}

/// Download every vehicle's `LogMessages.xml`, check each one, and only then replace the
/// downloaded set. Returns the new tables.
pub fn download() -> anyhow::Result<LogEnums> {
    let dir = download_dir().ok_or_else(|| anyhow::anyhow!("no data directory"))?;
    let tmp = dir.with_extension("tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let mut per_vehicle = HashMap::new();
    let mut per_vehicle_docs = HashMap::new();
    for v in VEHICLES {
        let url = format!("{BASE_URL}/{v}/LogMessages.xml");
        let xml = crate::net::get_text(&url, 32 << 20)?;
        let got = parse_logmessages(&xml);
        anyhow::ensure!(got.len() >= 10, "{url}: only {} named fields, not replacing", got.len());
        std::fs::write(tmp.join(format!("{v}.xml")), &xml)?;
        per_vehicle.insert(vehicle_of(v), got);
        per_vehicle_docs.insert(vehicle_of(v), parse_docs_xml(&xml));
    }
    let date = today();
    std::fs::write(tmp.join(FETCHED_FILE), &date)?;
    swap_dir(&tmp, &dir)?;
    let mut e = LogEnums::with_tables(per_vehicle, TableSource::Downloaded(date));
    e.per_vehicle_docs = per_vehicle_docs;
    Ok(e)
}

/// Replace `dest` with `tmp`, putting the old one back if that fails.
fn swap_dir(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    let old = dest.with_extension("old");
    let _ = std::fs::remove_dir_all(&old);
    let had_old = dest.exists();
    if had_old {
        std::fs::rename(dest, &old)?;
    }
    if let Err(e) = std::fs::rename(tmp, dest) {
        if had_old {
            let _ = std::fs::rename(&old, dest);
        }
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

fn today() -> String {
    let days =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or(0)
            as i64;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta, MsgTable};

    fn log(format: LogFormat, vehicle: VehicleType) -> Log {
        let mut l = Log::new(format);
        l.vehicle = vehicle;
        for (name, base) in [("GPS[1]", "GPS"), ("MODE", "MODE"), ("XKF4[0]", "XKF4")] {
            l.messages.insert(
                name.into(),
                MsgTable {
                    name: name.into(),
                    base: base.into(),
                    instance: None,
                    fields: vec![FieldMeta { name: "Status".into(), ..Default::default() }],
                    columns: vec![Column::Num(vec![3.0])],
                    time: vec![0.0],
                },
            );
        }
        l
    }

    #[test]
    fn arm_events_name_their_method() {
        let e = LogEnums::bundled();
        let l = log(LogFormat::DataFlashBin, VehicleType::Copter);
        let ev = |kind, desc: &str| logcore::Event { time: 1.0, kind, desc: desc.into() };
        let armed = ev(logcore::EventKind::Arm, "ARMED (method 2) FORCED");
        let named = e.event_desc(&l, &armed);
        assert!(!named.contains("method"), "{named}");
        assert!(named.starts_with("ARMED (") && named.ends_with(") FORCED"), "{named}");
        // Not a number of the table: kept as logged.
        let odd = ev(logcore::EventKind::Disarm, "DISARMED (method 9999)");
        assert_eq!(e.event_desc(&l, &odd), "DISARMED (method 9999)");
        let other = ev(logcore::EventKind::Event, "LANDED (method 2)");
        assert_eq!(e.event_desc(&l, &other), "LANDED (method 2)");
    }

    #[test]
    fn bundled_tables_name_common_fields() {
        let e = LogEnums::with_fields(parse_logmessages(BUNDLED), TableSource::Bundled);
        assert!(e.field_count() >= 60, "{}", e.field_count());
        let l = log(LogFormat::DataFlashBin, VehicleType::Plane);
        let gps = e.for_expr(&l, "GPS[1].Status").expect("instance resolves to GPS");
        assert_eq!(gps.label(6.0).as_deref(), Some("RTK_FIXED"));
        assert_eq!(e.for_expr(&l, "GPS.Status").unwrap().label(3.0).as_deref(), Some("FIX_3D"));
        assert_eq!(e.for_expr(&l, "MODE.Rsn").unwrap().label(1.0).as_deref(), Some("RC_COMMAND"));
        assert_eq!(e.for_expr(&l, "MODE.Mode").unwrap().label(11.0).as_deref(), Some("RTL"));
        let ss = e.for_expr(&l, "XKF4.SS").unwrap();
        assert!(ss.bitmask);
        assert!(e.for_expr(&l, "GPS.Status * 2").is_none(), "computed values have no names");
        assert!(e.for_expr(&l, "GPS[1].status").is_some(), "names follow the case-insensitive field lookup");
        assert!(e.for_expr(&l, "GPS.Spd").is_none());
        // A telemetry log uses only its own (MAVLink) names.
        assert!(e.for_expr(&log(LogFormat::Tlog, VehicleType::Plane), "GPS.Status").is_none());
    }

    #[test]
    fn a_vehicles_own_names_come_first() {
        let table = |name: &str| {
            let mut f = FieldEnums::new();
            let values = vec![EnumValue { value: 3, name: name.into(), description: String::new() }];
            f.insert(("GPS".into(), "Status".into()), Arc::new(EnumTable::new("t", false, values)));
            f
        };
        let per = HashMap::from([(VehicleType::Plane, table("PLANE_3")), (VehicleType::Blimp, table("BLIMP_3"))]);
        let e = LogEnums::with_tables(per, TableSource::Downloaded("2026-01-01".into()));
        let name = |v| e.for_expr(&log(LogFormat::DataFlashBin, v), "GPS.Status").unwrap().label(3.0);
        assert_eq!(name(VehicleType::Plane).as_deref(), Some("PLANE_3"));
        assert_eq!(name(VehicleType::Blimp).as_deref(), Some("BLIMP_3"));
        // A vehicle without its own table falls back to all of them together.
        assert!(name(VehicleType::Copter).is_some());
    }

    #[test]
    fn civil_date() {
        let d = today();
        assert_eq!(d.len(), 10);
        assert!(d.starts_with("20"), "{d}");
    }

    #[test]
    fn describes_fields_for_the_logs_vehicle() {
        let e = LogEnums::with_fields(parse_logmessages(BUNDLED), TableSource::Bundled);
        let mut l = log(LogFormat::DataFlashBin, VehicleType::Copter);
        l.messages.insert(
            "CTUN".into(),
            MsgTable {
                name: "CTUN".into(),
                base: "CTUN".into(),
                fields: vec![FieldMeta { name: "CRt".into(), ..Default::default() }],
                columns: vec![Column::Num(vec![0.0])],
                time: vec![0.0],
                ..Default::default()
            },
        );
        assert_eq!(e.doc(&l, "GPS[1]", "status").unwrap().text, e.doc(&l, "GPS", "Status").unwrap().text);
        assert!(!e.doc(&l, "GPS", "").unwrap().text.is_empty(), "the message's own description");
        assert_eq!(e.doc(&l, "CTUN", "CRt").unwrap().units, "m/s");
        l.vehicle = VehicleType::Sub;
        assert_eq!(e.doc(&l, "CTUN", "CRt").unwrap().units, "cm/s", "Sub documents it differently");
        assert!(e.doc(&l, "CTUN", "NoSuchField").is_none());
        // A telemetry log has only its own descriptions.
        let mut t = log(LogFormat::Tlog, VehicleType::Copter);
        assert!(e.doc(&t, "GPS", "Status").is_none());
        t.docs.insert(("GPS".into(), "Status".into()), "fix type".into());
        assert_eq!(e.doc(&t, "GPS", "Status").unwrap().text, "fix type");
    }
}
