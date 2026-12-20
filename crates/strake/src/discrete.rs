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
    pub source: TableSource,
}

impl LogEnums {
    /// The bundled tables, overlaid with a downloaded set if there is one.
    pub fn load() -> LogEnums {
        let mut per_vehicle = HashMap::new();
        let mut source = TableSource::Bundled;
        if let Some(dir) = download_dir() {
            if let Ok(date) = std::fs::read_to_string(dir.join(FETCHED_FILE)) {
                for v in VEHICLES {
                    if let Ok(xml) = std::fs::read_to_string(dir.join(format!("{v}.xml"))) {
                        let got = parse_logmessages(&xml);
                        if !got.is_empty() {
                            per_vehicle.insert(vehicle_of(v), got);
                        }
                    }
                }
                // Only if the files are really there: a lone date says nothing.
                if !per_vehicle.is_empty() {
                    source = TableSource::Downloaded(date.trim().to_string());
                }
            }
        }
        LogEnums::with_tables(per_vehicle, source)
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
        LogEnums { fields, per_vehicle: HashMap::new(), modes, source }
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

    /// The table for a series, if its expression is a single field with named values.
    /// Anything computed from a field (`GPS.Status * 2`) is just a number.
    pub fn for_expr(&self, log: &Log, expr: &str) -> Option<Arc<EnumTable>> {
        match expr::parse(expr).ok()? {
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
    for v in VEHICLES {
        let url = format!("{BASE_URL}/{v}/LogMessages.xml");
        let xml = crate::net::get_text(&url, 32 << 20)?;
        let got = parse_logmessages(&xml);
        anyhow::ensure!(got.len() >= 10, "{url}: only {} named fields, not replacing", got.len());
        std::fs::write(tmp.join(format!("{v}.xml")), &xml)?;
        per_vehicle.insert(vehicle_of(v), got);
    }
    let date = today();
    std::fs::write(tmp.join(FETCHED_FILE), &date)?;
    swap_dir(&tmp, &dir)?;
    Ok(LogEnums::with_tables(per_vehicle, TableSource::Downloaded(date)))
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
}
