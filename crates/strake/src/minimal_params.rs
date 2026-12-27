//! Minimal configuration export: a `.param` file without what belongs to one vehicle
//! (calibrations, sensor IDs, RC setup and the like), so a setup can go onto another
//! airframe. Each group can be ticked back in.
//!
//! The groups and their parameters are those of WebTools' Hardware Report
//! (`setup_minimal_param` and `save_minimal_parameters`). The IMUs' temperature calibration,
//! which Hardware Report keeps, is always left out: it is fitted to one board's IMUs and
//! means nothing on another.

use crate::state::{AppState, LogId};
use logcore::Log;

/// One group the user can tick back in: its parameter names, a name ending in `*` standing
/// for every parameter starting with what comes before it.
pub struct Group {
    pub section: &'static str,
    pub label: &'static str,
    pub names: Vec<String>,
}

/// Never saved (a name ending in `*` stands for every parameter starting with what comes
/// before it): counters the vehicle keeps for itself, read-only values, and the IMUs'
/// temperature calibration (`INS_TCAL_OPTIONS`, a setting, stays).
pub const ALWAYS_OUT: &[&str] = &[
    "INS_TCAL1_*",
    "INS_TCAL2_*",
    "INS_TCAL3_*",
    "INS4_TCAL_*",
    "INS5_TCAL_*",
    "STAT_BOOTCNT",
    "STAT_FLTTIME",
    "STAT_RUNTIME",
    "STAT_RESET",
    "STAT_FLTCNT",
    "STAT_DISTFLWN",
    "SYS_NUM_RESETS",
    "FORMAT_VERSION",
    "MIS_TOTAL",
    "FENCE_TOTAL",
    "RALLY_TOTAL",
];

fn xyz(prefix: &str) -> [String; 3] {
    ["X", "Y", "Z"].map(|a| format!("{prefix}{a}"))
}

/// Every group, in the order shown.
pub fn groups() -> Vec<Group> {
    let mut out = Vec::new();
    let mut add = |section, label, names: Vec<String>| out.push(Group { section, label, names });

    // IMUs: INS_ for the first three (the first without a number), INS4_ and INS5_ after.
    let (mut gyro, mut accel, mut use_, mut pos) = (vec![], vec![], vec![], vec![]);
    for i in 1..=5 {
        let prefix = if i > 3 { format!("INS{i}") } else { "INS".into() };
        let full = if i < 4 { i.to_string() } else { String::new() };
        let num = if i == 1 { "" } else { full.as_str() };
        let g = format!("{prefix}_GYR{num}");
        gyro.extend(xyz(&format!("{g}OFFS_")));
        gyro.push(format!("{g}_ID"));
        gyro.push(format!("{prefix}_GYR{full}_CALTEMP"));
        let a = format!("{prefix}_ACC{num}");
        accel.extend(xyz(&format!("{a}OFFS_")));
        accel.extend(xyz(&format!("{a}SCAL_")));
        accel.push(format!("{a}_ID"));
        accel.push(format!("{prefix}_ACC{full}_CALTEMP"));
        use_.push(format!("{prefix}_USE{num}"));
        pos.extend(xyz(&format!("{prefix}_POS{full}_")));
    }
    add("Inertial sensors", "Gyro", gyro);
    add("Inertial sensors", "Accel", accel);
    add("Inertial sensors", "Use", use_);
    add("Inertial sensors", "Position", pos);

    // Compasses 1 to 3 (the first without a number); IDs 4 to 8 are only listed.
    let (mut cal, mut ids, mut use_, mut order) = (vec![], vec![], vec![], vec![]);
    for i in 1..=3 {
        let n = if i == 1 { String::new() } else { i.to_string() };
        for v in ["OFS", "DIA", "ODI", "MOT"] {
            cal.extend(xyz(&format!("COMPASS_{v}{n}_")));
        }
        cal.push(format!("COMPASS_SCALE{n}"));
        cal.push(format!("COMPASS_ORIENT{n}"));
        ids.push(format!("COMPASS_DEV_ID{n}"));
        ids.push(if i == 1 { "COMPASS_EXTERNAL".into() } else { format!("COMPASS_EXTERN{i}") });
        use_.push(format!("COMPASS_USE{n}"));
        order.push(format!("COMPASS_PRIO{i}_ID"));
    }
    ids.extend((4..=8).map(|i| format!("COMPASS_DEV_ID{i}")));
    add("Compass", "Calibration", cal);
    add("Compass", "Ordering", order);
    add("Compass", "IDs", ids);
    add("Compass", "Use", use_);
    add("Compass", "Declination", vec!["COMPASS_DEC".into()]);

    let (mut cal, mut ids, mut wind) = (vec![], vec![], vec![]);
    for i in 1..=3 {
        cal.push(format!("BARO{i}_GND_PRESS"));
        ids.push(format!("BARO{i}_DEVID"));
        wind.extend(["ENABLE", "FWD", "BCK", "RGT", "LFT", "UP", "DN"].map(|f| format!("BARO{i}_WCF_{f}")));
    }
    add("Barometer", "Calibration", cal);
    add("Barometer", "IDs", ids);
    add("Barometer", "Wind compensation", wind);

    let (mut ty, mut cal, mut use_) = (vec![], vec![], vec![]);
    for i in 1..=2 {
        let p = if i == 1 { "ARSPD_".to_string() } else { format!("ARSPD{i}_") };
        let tube = if i == 1 { "TUBE_ORDER" } else { "TUBE_ORDR" };
        ty.extend(["TYPE", "DEVID", "BUS", "PIN", "PSI_RANGE", tube, "SKIP_CAL"].map(|f| format!("{p}{f}")));
        cal.extend(["OFFSET", "RATIO", "AUTOCAL"].map(|f| format!("{p}{f}")));
        use_.push(format!("{p}USE"));
    }
    add("Airspeed", "Type", ty);
    add("Airspeed", "Calibration", cal);
    add("Airspeed", "Use", use_);

    add("AHRS", "Trim", xyz("AHRS_TRIM_").into());
    add("AHRS", "Orientation", vec!["AHRS_ORIENTATION".into()]);

    let rc = |fields: &[&str]| (1..=16).flat_map(|i| fields.iter().map(move |f| format!("RC{i}_{f}"))).collect();
    add("RC", "Calibration", rc(&["MIN", "MAX", "TRIM"]));
    add("RC", "Reversals", rc(&["REVERSED"]));
    add("RC", "Dead zone", rc(&["DZ"]));
    add("RC", "Options", rc(&["OPTION"]));
    add(
        "RC",
        "Flight modes",
        std::iter::once("FLTMODE_CH".to_string()).chain((1..=6).map(|i| format!("FLTMODE{i}"))).collect(),
    );

    // Stream rates of each MAVLink port: SRn_ (n from 0), or MAVn_ in newer firmware (from 1).
    const STREAMS: [&str; 11] = [
        "RAW_SENS", "EXT_STAT", "RC_CHAN", "RAW_CTRL", "POSITION", "EXTRA1", "EXTRA2", "EXTRA3", "PARAMS", "ADSB",
        "OPTIONS",
    ];
    const PORTS: [&str; 7] =
        ["MAVLink 1", "MAVLink 2", "MAVLink 3", "MAVLink 4", "MAVLink 5", "MAVLink 6", "MAVLink 7"];
    for (i, label) in PORTS.iter().enumerate() {
        let names =
            STREAMS.iter().map(|s| format!("SR{i}_{s}")).chain(STREAMS.iter().map(|s| format!("MAV{}_{s}", i + 1)));
        add("Stream rates", label, names.collect());
    }

    add("OSD", "General", vec!["OSD_*".into()]);
    for (i, label) in
        ["Screen 1", "Screen 2", "Screen 3", "Screen 4", "Parameter screen 1", "Parameter screen 2"].iter().enumerate()
    {
        add("OSD", label, vec![format!("OSD{}_*", i + 1)]);
    }
    out
}

/// The parameters of `log` that `names` stand for, in the log's order.
pub fn matching<'a>(names: &[String], log: &'a Log) -> Vec<&'a str> {
    log.params
        .keys()
        .filter(|p| names.iter().any(|n| n.strip_suffix('*').map_or(n == *p, |pre| p.starts_with(pre))))
        .map(String::as_str)
        .collect()
}

/// Whether `name` is at its default (and the log says what that is).
fn at_default(log: &Log, name: &str) -> bool {
    // Parameters are float32 on the vehicle.
    log.params.get(name).is_some_and(|p| p.default.is_some_and(|d| d as f32 == p.value as f32))
}

/// The parameters of each group: those of the base (every one, or with `changed_only`, those
/// not at their default).
pub fn present<'a>(log: &'a Log, groups: &[Group], changed_only: bool) -> Vec<Vec<&'a str>> {
    groups
        .iter()
        .map(|g| matching(&g.names, log).into_iter().filter(|p| !(changed_only && at_default(log, p))).collect())
        .collect()
}

/// The minimal configuration of `log`: every parameter (or with `changed_only`, those not at
/// their default), less [`ALWAYS_OUT`] and the groups whose `keep` is false, in natural
/// order (`RC2` before `RC10`), as Hardware Report writes them.
pub fn minimal(log: &Log, groups: &[Group], keep: &[bool], changed_only: bool) -> Vec<(String, f64)> {
    let always: Vec<String> = ALWAYS_OUT.iter().map(|s| s.to_string()).collect();
    let mut out_of: std::collections::HashSet<&str> = matching(&always, log).into_iter().collect();
    for (g, _) in groups.iter().zip(keep).filter(|(_, k)| !**k) {
        out_of.extend(matching(&g.names, log));
    }
    let mut rows: Vec<(String, f64)> = log
        .params
        .values()
        .filter(|p| !out_of.contains(p.name.as_str()) && !(changed_only && at_default(log, &p.name)))
        .map(|p| (p.name.clone(), p.value))
        .collect();
    rows.sort_by(|a, b| digits_cmp(&a.0, &b.0));
    rows
}

/// Compare names with each run of digits as a number: `RC2_MIN` before `RC10_MIN`.
fn digits_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    loop {
        match (x.first(), y.first()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let run = |s: &[u8]| s.iter().take_while(|c| c.is_ascii_digit()).count();
                let (n, m) = (run(x), run(y));
                // Leading zeros aside, a longer run of digits is the larger number.
                let zeros = |s: &[u8]| s.iter().take_while(|&&c| c == b'0').count();
                let (p, q) = (&x[zeros(&x[..n])..n], &y[zeros(&y[..m])..m]);
                let o = p.len().cmp(&q.len()).then_with(|| p.cmp(q));
                if o != Ordering::Equal {
                    return o;
                }
                (x, y) = (&x[n..], &y[m..]);
            }
            (Some(c), Some(d)) if c != d => return c.cmp(d),
            _ => (x, y) = (&x[1..], &y[1..]),
        }
    }
}

/// A `.param` file's text: `NAME,value` lines, each value as the float the vehicle holds.
pub fn param_text(rows: &[(String, f64)]) -> String {
    rows.iter().map(|(n, v)| format!("{n},{}\n", *v as f32)).collect()
}

/// The dialog's state: which log, the base, and which groups go back in.
pub struct Dialog {
    pub log: LogId,
    pub changed_only: bool,
    pub keep: Vec<bool>,
    groups: Vec<Group>,
    /// What the choices give, worked out again only when they change.
    cache: Option<Cache>,
}

/// For (changed only, keep): whether each group has parameters from the base and what its
/// hover lists, and the rows to save.
struct Cache {
    key: (bool, Vec<bool>),
    groups: Vec<(bool, String)>,
    rows: Vec<(String, f64)>,
}

impl Dialog {
    /// For `log`: changed from defaults when the log has them (as Hardware Report starts),
    /// every group left out.
    pub fn new(id: LogId, log: &Log) -> Self {
        let groups = groups();
        let changed_only = log.params.values().any(|p| p.default.is_some());
        Dialog { log: id, changed_only, keep: vec![false; groups.len()], groups, cache: None }
    }

    /// The cache for the current choices, taken out (put it back after use).
    fn take_cache(&mut self, log: &Log) -> Cache {
        let key = (self.changed_only, self.keep.clone());
        match self.cache.take() {
            Some(c) if c.key == key => c,
            _ => {
                let groups = present(log, &self.groups, self.changed_only)
                    .iter()
                    .zip(&self.groups)
                    .map(|(names, g)| {
                        let tip = match names.len() {
                            0 if !matching(&g.names, log).is_empty() => {
                                "None changed from its default in this log".to_string()
                            }
                            0 => "None in this log".to_string(),
                            n if n > 24 => format!("{n} parameters: {}, …", names[..24].join(", ")),
                            _ => names.join(", "),
                        };
                        (!names.is_empty(), tip)
                    })
                    .collect();
                let rows = minimal(log, &self.groups, &self.keep, self.changed_only);
                Cache { key, groups, rows }
            }
        }
    }
}

/// The dialog, while open.
pub fn window(ctx: &egui::Context, st: &mut AppState) {
    use egui::RichText;
    let Some(mut dlg) = st.export_minimal.take() else { return };
    let Some(l) = st.log(dlg.log) else { return };
    let (log, name) = (l.log.clone(), l.name.clone());
    let has_defaults = log.params.values().any(|p| p.default.is_some());
    let c = dlg.take_cache(&log);
    let rows = &c.rows;
    let mut save = false;
    let closed = crate::dialog::modal(ctx, "minimal-params", "Export minimal parameters", 560.0, |ui| {
        ui.label(
            "The parameters without what belongs to this vehicle alone, to set up another airframe \
             like it. Tick a group to keep it.",
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Start from:");
            ui.radio_value(&mut dlg.changed_only, false, "All parameters");
            ui.add_enabled_ui(has_defaults, |ui| {
                ui.radio_value(&mut dlg.changed_only, true, "Changed from defaults")
                    .on_disabled_hover_text("This log doesn't hold the parameters' defaults");
            });
        });
        ui.add_space(4.0);
        egui::Grid::new("minimal-groups").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            let mut i = 0;
            while i < dlg.groups.len() {
                let section = dlg.groups[i].section;
                ui.label(RichText::new(section).strong());
                ui.horizontal_wrapped(|ui| {
                    while i < dlg.groups.len() && dlg.groups[i].section == section {
                        let (any, tip) = &c.groups[i];
                        let r = ui.add_enabled(*any, egui::Checkbox::new(&mut dlg.keep[i], dlg.groups[i].label));
                        if *any {
                            r.on_hover_text(tip);
                        } else {
                            r.on_disabled_hover_text(tip);
                        }
                        i += 1;
                    }
                });
                ui.end_row();
            }
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "{} parameters to save. Never saved: the vehicle's counters, read-only values, and \
             the IMUs' temperature calibration (fitted to this board's IMUs).",
                rows.len()
            ))
            .weak(),
        )
        .on_hover_text(ALWAYS_OUT.join(", "));
        crate::dialog::buttons(ui, |ui| {
            save = ui.add_enabled(!rows.is_empty(), egui::Button::new("Save…")).clicked();
        });
    });
    let mut open = !closed;
    if save {
        let stem = name.rsplit_once('.').map_or(name.clone(), |(a, _)| a.to_string());
        if let Some(p) = crate::plot_export::save_dialog(&format!("{stem}_minimal"), "Parameters", "param") {
            match crate::util::write_atomic(&p, param_text(rows).as_bytes()) {
                Ok(()) => st.notices.push((format!("Exported {} parameters to {}", rows.len(), p.display()), false)),
                Err(e) => st.notices.push((format!("Could not write {}: {e}", p.display()), true)),
            }
            open = false;
        }
    }
    if open {
        dlg.cache = Some(c);
        st.export_minimal = Some(dlg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{LogFormat, Param};

    fn log(params: &[(&str, f64, Option<f64>)]) -> Log {
        let mut log = Log::new(LogFormat::DataFlashBin);
        for &(n, v, d) in params {
            log.params.insert(n.into(), Param { name: n.into(), value: v, default: d, history: vec![] });
        }
        log
    }

    fn group<'a>(gs: &'a [Group], section: &str, label: &str) -> &'a Group {
        gs.iter().find(|g| g.section == section && g.label == label).unwrap()
    }

    /// The names as Hardware Report builds them, for the instances whose names differ.
    #[test]
    fn names_follow_hardware_report() {
        let gs = groups();
        let has = |s, l, n: &str| assert!(group(&gs, s, l).names.iter().any(|x| x == n), "{s} {l}: {n}");
        has("Inertial sensors", "Gyro", "INS_GYROFFS_X");
        has("Inertial sensors", "Gyro", "INS_GYR2OFFS_Z");
        has("Inertial sensors", "Gyro", "INS_GYR1_CALTEMP");
        has("Inertial sensors", "Gyro", "INS4_GYROFFS_Y");
        has("Inertial sensors", "Gyro", "INS4_GYR_CALTEMP");
        has("Inertial sensors", "Accel", "INS_ACC3SCAL_Y");
        has("Inertial sensors", "Accel", "INS5_ACC_ID");
        has("Inertial sensors", "Use", "INS_USE");
        has("Inertial sensors", "Use", "INS_USE3");
        has("Inertial sensors", "Use", "INS4_USE");
        has("Inertial sensors", "Position", "INS_POS1_X");
        has("Inertial sensors", "Position", "INS5_POS_Z");
        has("Compass", "Calibration", "COMPASS_ODI2_Y");
        has("Compass", "Calibration", "COMPASS_MOT_Z");
        has("Compass", "IDs", "COMPASS_EXTERNAL");
        has("Compass", "IDs", "COMPASS_EXTERN3");
        has("Compass", "IDs", "COMPASS_DEV_ID8");
        has("Compass", "Ordering", "COMPASS_PRIO3_ID");
        has("Barometer", "Wind compensation", "BARO2_WCF_DN");
        has("Airspeed", "Type", "ARSPD_TUBE_ORDER");
        has("Airspeed", "Type", "ARSPD2_TUBE_ORDR");
        has("Airspeed", "Calibration", "ARSPD2_AUTOCAL");
        has("RC", "Calibration", "RC16_TRIM");
        has("RC", "Flight modes", "FLTMODE_CH");
        has("Stream rates", "MAVLink 1", "SR0_EXTRA3");
        has("Stream rates", "MAVLink 1", "MAV1_EXTRA3");
        has("Stream rates", "MAVLink 7", "SR6_OPTIONS");
        has("OSD", "Parameter screen 2", "OSD6_*");
        assert_eq!(gs.len(), 4 + 5 + 3 + 3 + 2 + 5 + 7 + 7);
    }

    #[test]
    fn leaves_out_groups_counters_and_defaults() {
        let l = log(&[
            ("RC10_MIN", 1000.0, Some(1100.0)),
            ("RC2_MIN", 1000.0, Some(1100.0)),
            ("ATC_RAT_RLL_P", 0.12, Some(0.135)),
            ("ATC_RAT_PIT_P", 0.135, Some(0.135)),
            ("INS_GYROFFS_X", 0.01, Some(0.0)),
            ("INS_TCAL1_ENABLE", 1.0, Some(0.0)),
            ("INS4_TCAL_ACC1_X", 0.5, Some(0.0)),
            ("INS_TCAL_OPTIONS", 1.0, Some(0.0)),
            ("OSD1_ALT_EN", 1.0, Some(0.0)),
            ("OSD_TYPE", 1.0, Some(0.0)),
            ("STAT_BOOTCNT", 50.0, Some(0.0)),
            ("SERIAL1_BAUD", 57.0, None),
        ]);
        let gs = groups();
        let keep = vec![false; gs.len()];
        let names = |rows: Vec<(String, f64)>| rows.into_iter().map(|r| r.0).collect::<Vec<_>>();
        // Changed only: the setting at its default goes; one without a default stays.
        assert_eq!(names(minimal(&l, &gs, &keep, true)), ["ATC_RAT_RLL_P", "INS_TCAL_OPTIONS", "SERIAL1_BAUD"]);
        assert_eq!(
            names(minimal(&l, &gs, &keep, false)),
            ["ATC_RAT_PIT_P", "ATC_RAT_RLL_P", "INS_TCAL_OPTIONS", "SERIAL1_BAUD"]
        );
        // RC calibration and OSD screen 1 back in, in natural order. Temperature calibration
        // stays out with every group in.
        assert!(!names(minimal(&l, &gs, &vec![true; gs.len()], false))
            .iter()
            .any(|n| n.contains("TCAL") && n != "INS_TCAL_OPTIONS"));
        let mut keep = keep;
        let at = |s, lb| gs.iter().position(|g| g.section == s && g.label == lb).unwrap();
        keep[at("RC", "Calibration")] = true;
        keep[at("OSD", "Screen 1")] = true;
        assert_eq!(
            names(minimal(&l, &gs, &keep, true)),
            ["ATC_RAT_RLL_P", "INS_TCAL_OPTIONS", "OSD1_ALT_EN", "RC2_MIN", "RC10_MIN", "SERIAL1_BAUD"]
        );
        // What each group holds, from the base.
        let p = present(&l, &gs, true);
        assert_eq!(p[at("OSD", "General")], ["OSD_TYPE"]);
        assert!(p[at("Compass", "Declination")].is_empty());
    }

    #[test]
    fn natural_order() {
        let mut v = ["RC10_MIN", "RC2_MIN", "RC1_MIN", "RC1_MAX", "SR0_ADSB", "SERVO10_MIN", "SERVO9_MIN", "A"];
        v.sort_by(|a, b| digits_cmp(a, b));
        assert_eq!(v, ["A", "RC1_MAX", "RC1_MIN", "RC2_MIN", "RC10_MIN", "SERVO9_MIN", "SERVO10_MIN", "SR0_ADSB"]);
    }

    #[test]
    fn param_text_writes_floats() {
        let rows = vec![("A".to_string(), 0.1f32 as f64), ("B".to_string(), 57.0)];
        assert_eq!(param_text(&rows), "A,0.1\nB,57\n");
    }
}
