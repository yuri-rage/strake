//! Graph presets in MAVExplorer syntax ("ATT.DesRoll ATT.Roll", ":2" = right axis).
//!
//! Built-in presets are always available. MAVExplorer `mavgraphs.xml`-format files
//! placed in `<config dir>/presets/` are loaded too, so existing preset libraries
//! work unchanged.

#[derive(Clone, Debug)]
pub struct Preset {
    /// Menu path, e.g. "Attitude/Roll".
    pub name: String,
    /// One or more graph specs; each becomes a series group.
    pub spec: String,
    pub description: String,
    /// Bring the Spectrum pane to the front when chosen (the notch tuning presets).
    pub show_spectrum: bool,
}

/// One menu entry: (name within its group, spec, description, show spectrum).
pub type MenuItem = (String, String, String, bool);

/// The presets that apply to one log, grouped by the part of their name before the first `/`.
pub struct Applicable {
    pub groups: Vec<(String, Vec<MenuItem>)>,
    /// A DataFlash log without IMU samples, for the notch presets to say how to log them.
    pub no_samples: bool,
}

/// The presets that resolve against `log`.
pub fn applicable(presets: &[Preset], log: &logcore::Log) -> Applicable {
    let mut groups: Vec<(String, Vec<MenuItem>)> = Vec::new();
    let notch = notch(log);
    for p in presets.iter().chain(&notch) {
        let Some(spec) = p.resolve(log) else {
            continue;
        };
        let (g, n) = p.name.split_once('/').unwrap_or(("Other", &p.name));
        let entry = match groups.iter_mut().find(|(gg, _)| gg == g) {
            Some(e) => e,
            None => {
                groups.push((g.to_string(), Vec::new()));
                groups.last_mut().unwrap()
            }
        };
        entry.1.push((n.to_string(), spec.to_string(), p.description.clone(), p.show_spectrum));
    }
    let no_samples = notch.is_empty() && log.format != logcore::LogFormat::Tlog;
    Applicable { groups, no_samples }
}

const BUILTIN: &[(&str, &str)] = &[
    ("Attitude/Roll", "ATT.DesRoll ATT.Roll"),
    ("Attitude/Pitch", "ATT.DesPitch ATT.Pitch"),
    ("Attitude/Yaw", "ATT.DesYaw ATT.Yaw"),
    ("Attitude/Roll & Pitch error", "ATT.DesRoll-ATT.Roll ATT.DesPitch-ATT.Pitch"),
    ("Rates/Roll", "RATE.RDes RATE.R"),
    ("Rates/Pitch", "RATE.PDes RATE.P"),
    ("Rates/Yaw", "RATE.YDes RATE.Y"),
    ("Vibration/Levels", "VIBE.VibeX VIBE.VibeY VIBE.VibeZ"),
    ("Vibration/Clipping", "VIBE.Clip"),
    ("Vibration/Raw accel", "IMU.AccX IMU.AccY IMU.AccZ"),
    ("Power/Battery", "BAT.Volt BAT.Curr:2"),
    ("Power/Consumed mAh", "BAT.CurrTot"),
    ("Power/Board Vcc", "POWR.Vcc"),
    ("Altitude/Copter CTUN", "CTUN.DAlt CTUN.Alt CTUN.BAlt"),
    ("Altitude/Baro vs GPS", "BARO.Alt GPS.Alt:2"),
    ("Altitude/Relative to home", "POS.RelHomeAlt"),
    ("Navigation/Ground speed", "GPS.Spd"),
    ("Navigation/Airspeed", "ARSP.Airspeed"),
    ("Navigation/Plane TECS", "TECS.h TECS.hdem"),
    ("GPS/Satellites & HDOP", "GPS.NSats GPS.HDop:2"),
    ("GPS/Fix status", "GPS.Status"),
    ("RC/Inputs 1-4", "RCIN.C1 RCIN.C2 RCIN.C3 RCIN.C4"),
    ("RC/Outputs 1-4", "RCOU.C1 RCOU.C2 RCOU.C3 RCOU.C4"),
    ("RC/Outputs 5-8", "RCOU.C5 RCOU.C6 RCOU.C7 RCOU.C8"),
    ("Throttle/Copter hover", "CTUN.ThI CTUN.ThO CTUN.ThH"),
    ("EKF/Innovation ratios", "XKF4.SV XKF4.SP XKF4.SH XKF4.SM"),
    ("EKF/Position vs GPS", "XKF1.PN XKF1.PE"),
    ("Compass/Field", "MAG.MagX MAG.MagY MAG.MagZ"),
    ("Compass/Field strength", "sqrt(MAG.MagX**2+MAG.MagY**2+MAG.MagZ**2)"),
    ("System/CPU load", "PM.Load PM.NLon:2"),
    ("System/Loop time", "PM.MaxT"),
    ("Telemetry (tlog)/Attitude", "degrees(ATTITUDE.roll) degrees(ATTITUDE.pitch)"),
    ("Telemetry (tlog)/Battery", "SYS_STATUS.voltage_battery/1000 SYS_STATUS.current_battery/100:2"),
    ("Telemetry (tlog)/Altitude", "VFR_HUD.alt GLOBAL_POSITION_INT.relative_alt/1000"),
    ("Telemetry (tlog)/Speed", "VFR_HUD.groundspeed VFR_HUD.airspeed"),
];

pub fn config_dir() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("org", "ardupilot-tools", "strake").map(|d| d.config_dir().to_path_buf())
}

pub fn load_all() -> Vec<Preset> {
    let mut v: Vec<Preset> = BUILTIN
        .iter()
        .map(|(n, s)| Preset {
            name: n.to_string(),
            spec: s.to_string(),
            description: String::new(),
            show_spectrum: false,
        })
        .collect();
    if let Some(dir) = config_dir().map(|d| d.join("presets")) {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut files: Vec<_> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")))
                .collect();
            files.sort();
            for f in files {
                if let Ok(s) = std::fs::read_to_string(&f) {
                    v.extend(parse_mavgraphs(&s));
                }
            }
        }
    }
    v
}

/// Parse MAVExplorer's mavgraphs.xml format:
/// `<graphs><graph name="Group/Name"><description>..</description><expression>A.b C.d</expression></graph></graphs>`
pub fn parse_mavgraphs(xml: &str) -> Vec<Preset> {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return Vec::new();
    };
    doc.descendants()
        .filter(|n| n.has_tag_name("graph"))
        .filter_map(|g| {
            let name = g.attribute("name")?.to_string();
            let description = g
                .children()
                .find(|c| c.has_tag_name("description"))
                .and_then(|c| c.text())
                .unwrap_or("")
                .trim()
                .to_string();
            // A graph may list several alternative expressions (for different firmware);
            // keep them all separated by newlines and use the first that evaluates.
            let exprs: Vec<String> = g
                .children()
                .filter(|c| c.has_tag_name("expression"))
                .filter_map(|c| c.text())
                .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
                .collect();
            if exprs.is_empty() {
                return None;
            }
            Some(Preset { name, spec: exprs.join("\n"), description, show_spectrum: false })
        })
        .collect()
}

/// Menu group of the notch tuning presets.
pub const NOTCH_GROUP: &str = "Notch tuning";

/// Presets for setting up the gyro filters (harmonic notch, low-pass): each IMU's gyro
/// samples from before filtering (what the notch must remove) and after (what the
/// controllers get), from raw IMU logging (`GYR`) or the batch sampler (`ISBG`), with the
/// Spectrum pane brought forward. Raw logging is preferred: it is continuous. Empty when
/// the log has neither.
pub fn notch(log: &logcore::Log) -> Vec<Preset> {
    use logcore::FilterStage::{After, Before};
    use std::collections::BTreeMap;
    // (IMU, stage) -> table name, raw logging winning over batches.
    let mut found: BTreeMap<(usize, bool), (String, &'static str)> = BTreeMap::new();
    // IMUs whose "after filtering" batches are really unfiltered (sensor-rate logging).
    let mut unfiltered_after: Vec<usize> = Vec::new();
    for base in ["ISBG", "GYR"] {
        for t in log.messages.values().filter(|t| t.base == base && t.num("GyrX").is_some()) {
            let instance = t.instance.unwrap_or(0).max(0) as usize;
            let (imu, stage) = log.imu_sample_source(base, instance);
            if base == "ISBG" && log.batch_after_is_unfiltered(base, instance) {
                unfiltered_after.push(imu);
            }
            let what = if base == "GYR" { "raw IMU logging (GYR)" } else { "the batch sampler (ISBG, from ISBH/ISBD)" };
            // Raw logging wins over batches; among batches the first found (the lower
            // instance) stands.
            let key = (imu, stage == After);
            if base == "GYR" || !found.contains_key(&key) {
                found.insert(key, (t.name.clone(), what));
            }
        }
    }
    let axes = |t: &str| format!("{t}.GyrX {t}.GyrY {t}.GyrZ");
    let preset = |name: String, spec: String, description: String| Preset {
        name: format!("{NOTCH_GROUP}/{name}"),
        spec,
        description,
        show_spectrum: true,
    };
    let mut out = Vec::new();
    let imus: Vec<usize> = found.keys().map(|k| k.0).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    for imu in imus {
        let before = found.get(&(imu, false));
        let after = found.get(&(imu, true));
        let stage = |s: logcore::FilterStage| if s == Before { "before" } else { "after" };
        for (s, t) in [(Before, before), (After, after)] {
            let Some((t, what)) = t else { continue };
            let raw = t.starts_with("GYR");
            let note = match (s, after) {
                // The setting for the source in use: raw logging or the batch sampler.
                (Before, None) if raw => {
                    " Only the unfiltered samples are logged: to see what the filters leave, set INS_RAW_LOG_OPT \
                     to 9 (primary gyro) or 10 (all gyros), before and after filtering."
                }
                (Before, None) if unfiltered_after.contains(&imu) => {
                    " INS_LOG_BAT_OPT asks for samples after filtering too, but with its sensor-rate bit (1) set \
                     ArduPilot logs this IMU's gyro unfiltered both times, so there are none: set INS_LOG_BAT_OPT \
                     to 4 to log the filtered gyro."
                }
                (Before, None) => {
                    " Only the unfiltered samples are logged: to see what the filters leave, set INS_LOG_BAT_OPT \
                     to 4 (batch sampler) or, on 4.5 and later, INS_RAW_LOG_OPT to 9 (raw IMU logging)."
                }
                _ => "",
            };
            out.push(preset(
                format!("IMU {imu} gyro, {} filtering", stage(s)),
                axes(t),
                format!(
                    "Rotation rate samples from {what}, {} the gyro filters. Peaks in the Spectrum pane are \
                     vibration frequencies: the harmonic notch should sit on them.{note}",
                    stage(s)
                ),
            ));
        }
        if let (Some((b, _)), Some((a, _))) = (before, after) {
            for (axis, f) in [("roll", "GyrX"), ("pitch", "GyrY"), ("yaw", "GyrZ")] {
                out.push(preset(
                    format!("IMU {imu} {axis}, before and after filtering"),
                    format!("{b}.{f} {a}.{f}"),
                    format!(
                        "{} rate before and after the gyro filters, together in the Spectrum pane: what the \
                         notch and low-pass took out.",
                        axis[..1].to_uppercase() + &axis[1..]
                    ),
                ));
            }
        }
    }
    out
}

impl Preset {
    /// Choose the first alternative that can be drawn: each of its expressions reads a
    /// field, its fields all exist in the log, and it calls only functions strake has
    /// (MAVExplorer's files use a few more).
    pub fn resolve(&self, log: &logcore::Log) -> Option<&str> {
        self.spec.lines().find(|alt| {
            let parts = expr::split_graph_spec(alt);
            !parts.is_empty()
                && parts.iter().all(|(e, _)| {
                    // At least one field: a constant has no times to plot against.
                    expr::parse(e).is_ok_and(|p| {
                        let fields = p.fields();
                        p.functions_known()
                            && !fields.is_empty()
                            && fields.iter().all(|(m, f)| log.field(&format!("{m}.{f}")).is_some())
                    })
                })
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_mavgraphs() {
        let x = r#"<graphs><graph name="Test/One"><description>d</description>
            <expression>ATT.Roll ATT.DesRoll</expression><expression>AHR2.Roll</expression></graph></graphs>"#;
        let p = super::parse_mavgraphs(x);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].spec, "ATT.Roll ATT.DesRoll\nAHR2.Roll");
    }

    fn gyro_log(tables: &[(&str, &str, i64)], params: &[(&str, f64)]) -> logcore::Log {
        use logcore::{Column, FieldMeta, Log, LogFormat, MsgTable, Param};
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert("IMU".into(), MsgTable { base: "IMU".into(), ..Default::default() });
        for (name, base, inst) in tables {
            let fields = ["GyrX", "GyrY", "GyrZ"].map(|f| FieldMeta { name: f.into(), ..Default::default() });
            log.messages.insert(
                name.to_string(),
                MsgTable {
                    name: name.to_string(),
                    base: base.to_string(),
                    instance: Some(*inst),
                    fields: fields.to_vec(),
                    columns: vec![Column::Num(vec![0.0]); 3],
                    time: vec![0.0],
                },
            );
        }
        for (n, v) in params {
            log.params.insert(n.to_string(), Param { name: n.to_string(), value: *v, default: None, history: vec![] });
        }
        log
    }

    #[test]
    fn notch_presets_pair_samples_from_before_and_after_filtering() {
        let names = |log: &logcore::Log| {
            let p = super::notch(log);
            assert!(p.iter().all(|p| p.show_spectrum && p.resolve(log).is_some()));
            p.into_iter().map(|p| (p.name, p.spec)).collect::<Vec<_>>()
        };
        // Batches before and after (INS_LOG_BAT_OPT = 4), one IMU: ISBG[1] is IMU 0 filtered.
        let both = gyro_log(&[("ISBG[0]", "ISBG", 0), ("ISBG[1]", "ISBG", 1)], &[("INS_LOG_BAT_OPT", 4.0)]);
        let p = names(&both);
        assert_eq!(
            p[0],
            ("Notch tuning/IMU 0 gyro, before filtering".into(), "ISBG[0].GyrX ISBG[0].GyrY ISBG[0].GyrZ".into())
        );
        assert_eq!(p[1].0, "Notch tuning/IMU 0 gyro, after filtering");
        assert_eq!(
            p[2],
            ("Notch tuning/IMU 0 roll, before and after filtering".into(), "ISBG[0].GyrX ISBG[1].GyrX".into())
        );
        assert_eq!(p.len(), 5);
        // Only before: one preset, which says how to log the rest.
        let before = super::notch(&gyro_log(&[("ISBG[0]", "ISBG", 0)], &[]));
        assert_eq!(before.len(), 1);
        assert!(before[0].description.contains("INS_LOG_BAT_OPT"));
        // Raw logging wins over batches for the same IMU and stage.
        let raw = gyro_log(&[("ISBG[0]", "ISBG", 0), ("GYR[0]", "GYR", 0)], &[]);
        assert_eq!(names(&raw)[0].1, "GYR[0].GyrX GYR[0].GyrY GYR[0].GyrZ");
        assert!(super::notch(&gyro_log(&[], &[])).is_empty());
    }

    #[test]
    fn alternatives_with_unknown_functions_are_passed_over() {
        use logcore::{Column, FieldMeta, Log, LogFormat, MsgTable};
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "ATT".into(),
            MsgTable {
                name: "ATT".into(),
                base: "ATT".into(),
                instance: None,
                fields: vec![FieldMeta { name: "Roll".into(), ..Default::default() }],
                columns: vec![Column::Num(vec![1.0])],
                time: vec![0.0],
            },
        );
        let p = super::Preset {
            name: "x".into(),
            spec: "mag_heading(ATT.Roll)\nabs(ATT.Roll)".into(),
            description: String::new(),
            show_spectrum: false,
        };
        assert_eq!(p.resolve(&log), Some("abs(ATT.Roll)"));
    }
}
