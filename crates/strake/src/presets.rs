//! Graph presets in MAVExplorer syntax ("ATT.DesRoll ATT.Roll", ":2" = right axis).
//!
//! Built-in presets are always available, with MAVExplorer's own graphs (from MAVProxy,
//! under Presets → MAVExplorer). MAVExplorer `mavgraphs.xml`-format files placed in
//! `<config dir>/presets/` are loaded too, so existing preset libraries work unchanged.

#[derive(Clone, Debug)]
pub struct Preset {
    /// Menu path, e.g. "Attitude/Roll".
    pub name: String,
    /// One or more graph specs; each becomes a series group.
    pub spec: String,
    pub description: String,
    /// Bring the Spectrum pane to the front when chosen (the notch tuning presets).
    pub show_spectrum: bool,
    /// Saved from a plot (in [`SAVED_FILE`]), so it can be deleted from the menu.
    pub saved: bool,
}

/// One menu entry.
pub struct MenuItem {
    /// The name within its group.
    pub name: String,
    /// The whole name, `Group/Name`.
    pub full_name: String,
    pub spec: String,
    pub description: String,
    pub show_spectrum: bool,
    pub saved: bool,
}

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
    let motors = motors(log);
    // With Strake's own, above MAVExplorer's and the user's.
    let own = presets.iter().take_while(|p| BUILTIN.iter().any(|(n, _)| *n == p.name)).count();
    let (own, others) = presets.split_at(own);
    for p in own.iter().chain(&motors).chain(others).chain(&notch) {
        let Some(spec) = p.resolve(log) else {
            continue;
        };
        // A preset with no group (all are the user's: the built-in ones have groups) goes with
        // those saved from plots.
        let (g, n) = p.name.split_once('/').unwrap_or((USER_GROUP, &p.name));
        let entry = match groups.iter_mut().find(|(gg, _)| gg == g) {
            Some(e) => e,
            None => {
                groups.push((g.to_string(), Vec::new()));
                groups.last_mut().unwrap()
            }
        };
        entry.1.push(MenuItem {
            name: n.to_string(),
            full_name: p.name.clone(),
            spec: spec.to_string(),
            description: p.description.clone(),
            show_spectrum: p.show_spectrum,
            saved: p.saved,
        });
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
    ("RC/Outputs 9-12", "RCOU.C9 RCOU.C10 RCOU.C11 RCOU.C12"),
    ("Throttle/Copter hover", "CTUN.ThI CTUN.ThO CTUN.ThH"),
    ("EKF/Innovation ratios", "XKF4.SV XKF4.SP XKF4.SH XKF4.SM"),
    ("EKF/Position vs GPS", "XKF1.PN XKF1.PE"),
    ("EKF/Solution status", "XKF4.SS"),
    ("EKF/Fault status", "XKF4.FS"),
    ("Compass/Field", "MAG.MagX MAG.MagY MAG.MagZ"),
    ("Compass/Field strength", "sqrt(MAG.MagX**2+MAG.MagY**2+MAG.MagZ**2)"),
    ("System/CPU load", "PM.Load PM.NLon:2"),
    ("System/CAN frame rates", "delta(CANS.R) delta(CANS.T) delta(CANS.T+CANS.R)"),
    ("System/Loop time", "PM.MaxT"),
    ("System/Free memory", "PM.Mem"),
    ("Telemetry (tlog)/Attitude", "degrees(ATTITUDE.roll) degrees(ATTITUDE.pitch)"),
    ("Telemetry (tlog)/Battery", "SYS_STATUS.voltage_battery/1000 SYS_STATUS.current_battery/100:2"),
    ("Telemetry (tlog)/Altitude", "VFR_HUD.alt GLOBAL_POSITION_INT.relative_alt/1000"),
    ("Telemetry (tlog)/Speed", "VFR_HUD.groundspeed VFR_HUD.airspeed"),
    ("Telemetry (tlog)/EKF status", "EKF_STATUS_REPORT.flags"),
    (
        "Telemetry (tlog)/EKF variances",
        "EKF_STATUS_REPORT.velocity_variance EKF_STATUS_REPORT.pos_horiz_variance EKF_STATUS_REPORT.pos_vert_variance EKF_STATUS_REPORT.compass_variance EKF_STATUS_REPORT.terrain_alt_variance",
    ),
];

pub fn config_dir() -> Option<std::path::PathBuf> {
    crate::dirs::config_dir()
}

/// Where preset files go, MAVExplorer's and those saved from plots.
pub fn presets_dir() -> Option<std::path::PathBuf> {
    config_dir().map(|d| d.join("presets"))
}

/// The file presets saved from plots go in, in `presets_dir`: mavgraphs.xml format, so
/// MAVExplorer reads it too.
pub const SAVED_FILE: &str = "saved.xml";

/// A graph spec for series (expression, on the right axis): `ATT.DesRoll ATT.Roll BAT.Curr:2`.
/// Spaces in an expression would split it, so they are taken out (they matter only around
/// `and` and `or`, which become `&&` and `||`); a series plotted twice (from two logs) is
/// listed once.
pub fn spec_of(series: impl IntoIterator<Item = (String, bool)>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (e, right) in series {
        let e = expr::compact(&e);
        let part = if right { format!("{e}:2") } else { e };
        if !part.is_empty() && !parts.contains(&part) {
            parts.push(part);
        }
    }
    parts.join(" ")
}

/// What importing a graph file did.
#[derive(Debug)]
pub struct Imported {
    /// Where it was copied to (or the copy already there).
    pub dest: std::path::PathBuf,
    /// The graphs it holds.
    pub graphs: usize,
    /// Its series that Strake can't parse, as written, with why.
    pub bad: Vec<String>,
    /// The same file was already in the folder.
    pub already: bool,
}

/// Copy a MAVExplorer graph file (`mavgraphs.xml` format) into `dir`, after checking it holds
/// graphs. It keeps its name unless a different file has it (or it is `saved.xml`, the
/// presets saved from plots): then `name-2.xml`, `name-3.xml`…
pub fn import_file(src: &std::path::Path, dir: &std::path::Path) -> anyhow::Result<Imported> {
    let text = std::fs::read_to_string(src).map_err(|e| anyhow::anyhow!("{}: {e}", src.display()))?;
    let presets = parse_mavgraphs(&text);
    if presets.is_empty() {
        anyhow::bail!("{} has no MAVExplorer graphs (<graph> with an <expression>)", src.display());
    }
    let mut bad = Vec::new();
    for p in &presets {
        for line in p.spec.lines() {
            for (e, _) in expr::split_graph_spec(line) {
                match expr::parse(&e) {
                    Err(err) => bad.push(format!("{}: {e} ({err})", p.name)),
                    Ok(x) if !x.functions_known() => {
                        bad.push(format!("{}: {e} (a function Strake doesn't have)", p.name))
                    }
                    Ok(_) => {}
                }
            }
        }
    }
    std::fs::create_dir_all(dir)?;
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("graphs").to_string();
    let mut dest = None;
    for n in 1.. {
        let name = if n == 1 { format!("{stem}.xml") } else { format!("{stem}-{n}.xml") };
        let d = dir.join(&name);
        match std::fs::read_to_string(&d) {
            Ok(there) if there == text => return Ok(Imported { dest: d, graphs: presets.len(), bad, already: true }),
            // saved.xml is written by Save as preset: never take its name
            _ if name.eq_ignore_ascii_case(SAVED_FILE) => continue,
            Ok(_) => continue,
            Err(_) if d.exists() => continue,
            Err(_) => {
                dest = Some(d);
                break;
            }
        }
    }
    let dest = dest.expect("a free name");
    crate::util::write_atomic(&dest, text.as_bytes())?;
    Ok(Imported { dest, graphs: presets.len(), bad, already: false })
}

/// Import a graph file into the presets folder, reload the presets and say what happened.
pub fn import(st: &mut crate::state::AppState, src: &std::path::Path) {
    let Some(dir) = presets_dir() else {
        st.notices.push(("No configuration folder to keep presets in".into(), true));
        return;
    };
    match import_file(src, &dir) {
        Ok(r) => {
            let file = r.dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let mut msg = if r.already {
                format!("Presets: {file} is already there ({} graphs)", r.graphs)
            } else {
                format!("Presets: imported {} graphs as {file}", r.graphs)
            };
            if !r.bad.is_empty() {
                let shown: Vec<&str> = r.bad.iter().take(3).map(String::as_str).collect();
                msg.push_str(&format!(
                    "; {} series can't be plotted: {}{}",
                    r.bad.len(),
                    shown.join("; "),
                    if r.bad.len() > 3 { "…" } else { "" }
                ));
            }
            st.notices.push((msg, false));
            st.presets = load_all();
            st.presets_for = None;
        }
        Err(e) => st.notices.push((format!("Presets: {e:#}"), true)),
    }
}

/// Ask for graph files and import them.
pub fn import_dialog(st: &mut crate::state::AppState) {
    let Some(files) =
        crate::dialogs::dialog(crate::dialogs::Dir::Open).add_filter("MAVExplorer graphs", &["xml"]).pick_files()
    else {
        return;
    };
    if let Some(f) = files.first() {
        crate::dialogs::used(crate::dialogs::Dir::Open, f);
    }
    for f in files {
        import(st, &f);
    }
}

/// Show the presets folder in the system's file manager, making it first if need be.
pub fn open_folder(st: &mut crate::state::AppState) {
    let Some(dir) = presets_dir() else {
        st.notices.push(("No configuration folder".into(), true));
        return;
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        st.notices.push((format!("{}: {e}", dir.display()), true));
        return;
    }
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(program).arg(&dir).spawn() {
        st.notices.push((format!("Couldn't open {}: {e}", dir.display()), true));
    }
}

/// Presets as a mavgraphs.xml file.
fn to_mavgraphs(presets: &[Preset]) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<graphs>\n");
    for p in presets {
        out.push_str(&format!("  <graph name=\"{}\">\n", esc(&p.name)));
        if !p.description.is_empty() {
            out.push_str(&format!("    <description>{}</description>\n", esc(&p.description)));
        }
        for alt in p.spec.lines() {
            out.push_str(&format!("    <expression>{}</expression>\n", esc(alt)));
        }
        out.push_str("  </graph>\n");
    }
    out.push_str("</graphs>\n");
    out
}

/// Change the presets in `file`: drop the one named `remove` (if any), then add `add` (in
/// place of one with its name). Returns the file's path.
pub fn edit_saved(
    file: &std::path::Path,
    remove: Option<&str>,
    add: Option<Preset>,
) -> anyhow::Result<std::path::PathBuf> {
    let mut list = match std::fs::read_to_string(file) {
        Ok(s) => {
            let l = parse_mavgraphs(&s);
            // Never replace a file that holds something but no presets we could read.
            anyhow::ensure!(!l.is_empty() || !s.contains("<graph"), "{} could not be read", file.display());
            l
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    list.retain(|p| Some(p.name.as_str()) != remove && add.as_ref().is_none_or(|a| a.name != p.name));
    list.extend(add);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::util::write_atomic(file, to_mavgraphs(&list).as_bytes())?;
    Ok(file.to_path_buf())
}

/// Menu group for the user's presets: where Save as preset puts them unless told otherwise,
/// and where those from graph files without a group go.
pub const USER_GROUP: &str = "My presets";

/// Menu group of MAVExplorer's own graphs.
pub const MAVEXPLORER_GROUP: &str = "MAVExplorer";

/// MAVExplorer's built-in graph files, from MAVProxy (see `data/mavexplorer/README.md`).
const MAVEXPLORER_FILES: [&str; 4] = [
    include_str!("../data/mavexplorer/ekf3Graphs.xml"),
    include_str!("../data/mavexplorer/ekfGraphs.xml"),
    include_str!("../data/mavexplorer/mavgraphs.xml"),
    include_str!("../data/mavexplorer/mavgraphs2.xml"),
];

/// Mistakes in MAVProxy's graph files that keep graphs from ever plotting, corrected as
/// they are read (the files stay as MAVProxy has them). The same corrections are proposed
/// upstream in ArduPilot/MAVProxy#1836; once a refresh brings them in, the test below
/// fails, and the corrections it names can go.
fn upstream_corrections() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for axis in ["X", "Y", "Z"] {
        for i in [1, 2] {
            // A stray ")": a syntax error, in pymavlink too.
            out.push((format!("lowpass(IMU[{i}].Acc{axis}),{i},0.9)"), format!("lowpass(IMU[{i}].Acc{axis},{i},0.9)")));
        }
    }
    // The 3-IMU temperature graphs plot IMU 3 beside IMUs 0 to 2.
    out.push(("IMU[1].T:2 IMU[3].T:2".into(), "IMU[1].T:2 IMU[2].T:2".into()));
    // A function defined nowhere: the GPS velocity in the body frame, rotated by roll,
    // pitch and yaw (pymavlink's rotation_df(ATT).transposed()*gps_velocity_df(GPS),
    // written out, as the flow terms beside it are body-frame). Upstream now writes it in
    // that matrix form, which a refresh will need corrected in turn.
    let (spd, crs, vz) = ("GPS.Spd", "radians(GPS.GCrs-ATT.Yaw)", "GPS.VZ");
    let (r, p) = ("radians(ATT.Roll)", "radians(ATT.Pitch)");
    out.push(("gps_vel_body(GPS,ATT).x".into(), format!("cos({p})*{spd}*cos({crs})-sin({p})*{vz}")));
    out.push((
        "gps_vel_body(GPS,ATT).y".into(),
        format!("sin({r})*sin({p})*{spd}*cos({crs})+cos({r})*{spd}*sin({crs})+sin({r})*cos({p})*{vz}"),
    ));
    out
}

/// `line` with [`upstream_corrections`] made.
fn corrected(line: &str, fixes: &[(String, String)]) -> String {
    fixes.iter().fold(line.to_string(), |l, (from, to)| l.replace(from.as_str(), to))
}

/// MAVExplorer's graphs, under [`MAVEXPLORER_GROUP`], sorted by name as MAVExplorer lists
/// them. A name given twice (for different firmware) is one preset with both expressions:
/// the first that fits the log is used.
pub fn mavexplorer() -> Vec<Preset> {
    let fixes = upstream_corrections();
    let mut out: Vec<Preset> = Vec::new();
    for xml in MAVEXPLORER_FILES {
        for mut p in parse_mavgraphs(xml) {
            p.spec = p.spec.lines().map(|l| corrected(l, &fixes)).collect::<Vec<_>>().join("\n");
            let name = format!("{MAVEXPLORER_GROUP}/{}", p.name);
            match out.iter_mut().find(|q| q.name == name) {
                Some(q) => {
                    for line in p.spec.lines() {
                        if !q.spec.lines().any(|l| l == line) {
                            q.spec.push('\n');
                            q.spec.push_str(line);
                        }
                    }
                    if q.description.is_empty() {
                        q.description = p.description;
                    }
                }
                None => out.push(Preset { name, ..p }),
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Whether `p`, from a file in the presets folder, is one of MAVExplorer's own graphs as
/// bundled: a copy of MAVExplorer's files there would list them twice.
fn same_as_bundled(p: &Preset, bundled: &[Preset]) -> bool {
    bundled.iter().any(|b| {
        b.name.strip_prefix(MAVEXPLORER_GROUP).and_then(|n| n.strip_prefix('/')) == Some(p.name.as_str())
            && p.spec.lines().all(|l| {
                let l = corrected(l, &upstream_corrections());
                b.spec.lines().any(|bl| bl == l)
            })
    })
}

pub fn load_all() -> Vec<Preset> {
    let mut v = builtin();
    let bundled = mavexplorer();
    let is_bundled = |p: &Preset| same_as_bundled(p, &bundled);
    let mut files_presets = Vec::new();
    if let Some(dir) = presets_dir() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut files: Vec<_> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")))
                .collect();
            files.sort();
            for f in files {
                if let Ok(s) = std::fs::read_to_string(&f) {
                    let saved = f.file_name().is_some_and(|n| n == SAVED_FILE);
                    files_presets.extend(
                        parse_mavgraphs(&s)
                            .into_iter()
                            .filter(|p| saved || !is_bundled(p))
                            .map(|p| Preset { saved, ..p }),
                    );
                }
            }
        }
    }
    v.extend(bundled);
    v.extend(files_presets);
    v
}

/// A graph offered on an empty plot.
pub struct Common {
    pub label: &'static str,
    /// Its preset's name.
    pub name: &'static str,
    pub spec: &'static str,
}

/// What an empty plot offers: a label, and the built-in presets that can stand for it, best
/// first.
const COMMON: &[(&str, &[&str])] = &[
    ("Roll, desired and actual", &["Attitude/Roll"]),
    ("Attitude", &["Telemetry (tlog)/Attitude"]),
    ("Altitude", &["Altitude/Relative to home", "Altitude/Copter CTUN", "Telemetry (tlog)/Altitude"]),
    ("Speed", &["Navigation/Ground speed", "Telemetry (tlog)/Speed"]),
    ("Battery", &["Power/Battery", "Telemetry (tlog)/Battery"]),
    ("Vibration", &["Vibration/Levels"]),
];

/// The common graphs `log` has the fields for.
pub fn common(log: &logcore::Log) -> Vec<Common> {
    let find = |name: &str| BUILTIN.iter().find(|(n, _)| *n == name);
    let has = |spec: &str| {
        expr::split_graph_spec(spec).iter().all(|(e, _)| {
            crate::custom::parse(e).is_ok_and(|p| p.fields().iter().all(|(m, f)| log.has_field(&format!("{m}.{f}"))))
        })
    };
    COMMON
        .iter()
        .filter_map(|&(label, names)| {
            let &(name, spec) = names.iter().filter_map(|n| find(n)).find(|(_, spec)| has(spec))?;
            Some(Common { label, name, spec })
        })
        .collect()
}

/// Strake's own presets.
fn builtin() -> Vec<Preset> {
    BUILTIN
        .iter()
        .map(|(n, s)| Preset {
            name: n.to_string(),
            spec: s.to_string(),
            description: String::new(),
            show_spectrum: false,
            saved: false,
        })
        .collect()
}

/// The presets every installation has, without the user's files: Strake's own and
/// MAVExplorer's.
#[cfg(test)]
pub fn builtin_and_bundled() -> Vec<Preset> {
    let mut v = builtin();
    v.extend(mavexplorer());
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
            Some(Preset { name, spec: exprs.join("\n"), description, show_spectrum: false, saved: false })
        })
        .collect()
}

/// Menu group of the notch tuning presets.
pub const NOTCH_GROUP: &str = "Notch tuning";

/// The motors' outputs, on whichever channels `SERVOn_FUNCTION` puts them: numbered motors in
/// order, then throttles and helicopter rotor speed controls. None when the log names no
/// motors, or logs none of their outputs.
fn motors(log: &logcore::Log) -> Option<Preset> {
    // A .tlog's outputs 1-16 and 17-32 (port 1) share the same columns: with both sent, a
    // column isn't one output.
    let raw = log.messages.get("SERVO_OUTPUT_RAW").and_then(|t| t.num("port"));
    if raw.is_some_and(|port| port.iter().any(|&p| p != 0.0)) {
        return None;
    }
    let param = |name: &str| log.params.get(name).map(|p| p.value.round() as i32);
    let frame_class = match log.vehicle {
        logcore::VehicleType::Copter => param("FRAME_CLASS"),
        logcore::VehicleType::Plane if param("Q_ENABLE").is_some_and(|q| q != 0) => param("Q_FRAME_CLASS"),
        _ => None,
    };
    let mut found: Vec<(i32, usize, String)> = (1..=32)
        .filter_map(|ch| {
            let function = param(&format!("SERVO{ch}_FUNCTION"))?;
            let rank = motor_rank(function, frame_class)?;
            Some((rank, ch, crate::diagnostics::servo_output_field(log, ch)?))
        })
        .collect();
    if found.is_empty() {
        return None;
    }
    found.sort();
    let fields: Vec<&str> = found.iter().map(|(_, _, field)| field.as_str()).collect();
    let outputs: Vec<String> = found
        .iter()
        .map(|(_, ch, _)| {
            let function = param(&format!("SERVO{ch}_FUNCTION")).unwrap_or(0);
            format!("{} on output {ch}", crate::diagnostics::servo_function_name(function))
        })
        .collect();
    Some(Preset {
        name: "RC/Motors".into(),
        spec: fields.join(" "),
        description: format!("The motors' outputs, as SERVOn_FUNCTION assigns them: {}.", outputs.join(", ")),
        show_spectrum: false,
        saved: false,
    })
}

/// Where a servo function that drives a motor comes in the Motors preset, or None for one
/// that doesn't. Some frames have servos on motor numbers (AP_Motors).
fn motor_rank(function: i32, frame_class: Option<i32>) -> Option<i32> {
    let motor = match function {
        33..=40 => function - 32,
        82..=85 => function - 73,
        160..=179 => function - 147,
        // Throttle, ThrottleLeft, ThrottleRight, BoostThrottle, HeliRSC, HeliTailRSC.
        70 | 73 | 74 | 81 => return Some(function),
        31 | 32 => return Some(function + 100),
        _ => return None,
    };
    let servo = match frame_class {
        // Helicopters (single, dual, quad): the swashplates and the tail.
        Some(6 | 11 | 13) => true,
        // Tricopter: the yaw servo.
        Some(7) => motor == 7,
        // Single and coax copters: the flaps.
        Some(8 | 9) => motor <= 4,
        _ => false,
    };
    (!servo).then_some(motor)
}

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
        for t in log.messages.values().filter(|t| t.base == base && t.has_num("GyrX")) {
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
        saved: false,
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
                    crate::custom::parse(e).is_ok_and(|p| {
                        let fields = p.fields();
                        p.functions_known()
                            && !fields.is_empty()
                            && fields.iter().all(|(m, f)| log.has_field(&format!("{m}.{f}")))
                    })
                })
        })
    }
}

#[cfg(test)]
mod tests {
    /// A graph file is copied in under its own name, or a free one beside a different file
    /// of that name; saved.xml is never written; a file without graphs isn't taken.
    #[test]
    fn import_graph_files() {
        use super::*;
        let tmp = std::env::temp_dir().join(format!("strake-import-{}", std::process::id()));
        let (src, dir) = (tmp.join("src"), tmp.join("presets"));
        std::fs::create_dir_all(&src).unwrap();
        let xml = |e: &str| format!("<graphs><graph name=\"G\"><expression>ATT.Roll {e}</expression></graph></graphs>");
        let a = src.join("mine.xml");
        std::fs::write(&a, xml("ATT.Pitch")).unwrap();
        let r = import_file(&a, &dir).unwrap();
        assert_eq!((r.dest.file_name().unwrap().to_str().unwrap(), r.graphs, r.already), ("mine.xml", 1, false));
        assert!(r.bad.is_empty());
        assert!(import_file(&a, &dir).unwrap().already, "the same file again");
        std::fs::write(&a, xml("ATT.Pitch +")).unwrap();
        let r = import_file(&a, &dir).unwrap();
        assert_eq!(r.dest.file_name().unwrap(), "mine-2.xml");
        assert_eq!(r.bad.len(), 1, "{:?}", r.bad);
        let saved = src.join("saved.xml");
        std::fs::write(&saved, xml("")).unwrap();
        assert_eq!(import_file(&saved, &dir).unwrap().dest.file_name().unwrap(), "saved-2.xml");
        assert!(!dir.join("saved.xml").exists(), "never written by an import");
        // the presets folder's own saved.xml, dropped back in: already there
        std::fs::write(dir.join("saved.xml"), xml("ATT.Yaw")).unwrap();
        let own = src.join("own");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::copy(dir.join("saved.xml"), own.join("saved.xml")).unwrap();
        assert!(import_file(&own.join("saved.xml"), &dir).unwrap().already);
        // a function Strake doesn't have is counted
        std::fs::write(&a, xml("gps_vel_body(GPS,ATT).x")).unwrap();
        assert_eq!(import_file(&a, &dir).unwrap().bad.len(), 1);
        let empty = src.join("empty.xml");
        std::fs::write(&empty, "<graphs/>").unwrap();
        assert!(import_file(&empty, &dir).is_err());
        assert!(!dir.join("empty.xml").exists());
        assert_eq!(std::fs::read_to_string(dir.join("saved.xml")).unwrap(), xml("ATT.Yaw"), "saved.xml untouched");
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// MAVExplorer's graphs: all four files read, under one group, a name once.
    /// The written-out `gps_vel_body` is the GPS velocity in the body frame: Rᵀ·v, with R
    /// from the logged roll, pitch and yaw, as pymavlink rotates it.
    #[test]
    fn gps_vel_body_is_body_frame() {
        use super::*;
        use logcore::{Column, FieldMeta, LogFormat, MsgTable};
        // (roll, pitch, yaw, speed, course, VZ): level, tilted, climbing, banked and turned.
        type Row = (f64, f64, f64, f64, f64, f64);
        let rows: [Row; 5] = [
            (0.0, 0.0, 30.0, 5.0, 30.0, 0.0),
            (0.0, 10.0, 0.0, 10.0, 0.0, 0.0),
            (0.0, 30.0, 90.0, 10.0, 90.0, -2.0),
            (25.0, -15.0, 200.0, 8.0, 230.0, 1.5),
            (-40.0, 20.0, 350.0, 12.0, 10.0, -3.0),
        ];
        let table = |name: &str, fields: [&str; 3], cols: [Vec<f64>; 3]| MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: fields.iter().map(|f| FieldMeta { name: f.to_string(), ..Default::default() }).collect(),
            columns: cols.into_iter().map(Column::Num).collect(),
            time: (0..rows.len()).map(|i| i as f64).collect(),
        };
        let col = |f: fn(&Row) -> f64| rows.iter().map(f).collect::<Vec<f64>>();
        let mut log = logcore::Log::new(LogFormat::DataFlashBin);
        log.messages
            .insert("ATT".into(), table("ATT", ["Roll", "Pitch", "Yaw"], [col(|r| r.0), col(|r| r.1), col(|r| r.2)]));
        log.messages
            .insert("GPS".into(), table("GPS", ["Spd", "GCrs", "VZ"], [col(|r| r.3), col(|r| r.4), col(|r| r.5)]));
        let fixes = upstream_corrections();
        let fix = |from: &str| fixes.iter().find(|f| f.0 == from).unwrap().1.clone();
        let (x, y) = (fix("gps_vel_body(GPS,ATT).x"), fix("gps_vel_body(GPS,ATT).y"));
        // One series each in a graph line: no spaces.
        assert!(!x.contains(' ') && !y.contains(' '));
        let (xs, ys) = (expr::eval_str(&log, &x).unwrap().values, expr::eval_str(&log, &y).unwrap().values);
        for (i, &(roll, pitch, yaw, spd, crs, vz)) in rows.iter().enumerate() {
            let (sr, cr) = roll.to_radians().sin_cos();
            let (sp, cp) = pitch.to_radians().sin_cos();
            let (sy, cy) = yaw.to_radians().sin_cos();
            // Body to earth (Z-Y-X Euler, as Matrix3.from_euler), its first two columns.
            let r = [[cp * cy, sr * sp * cy - cr * sy], [cp * sy, sr * sp * sy + cr * cy], [-sp, sr * cp]];
            let v = [spd * crs.to_radians().cos(), spd * crs.to_radians().sin(), vz];
            let bx = r[0][0] * v[0] + r[1][0] * v[1] + r[2][0] * v[2];
            let by = r[0][1] * v[0] + r[1][1] * v[1] + r[2][1] * v[2];
            assert!(
                (xs[i] - bx).abs() < 1e-9 && (ys[i] - by).abs() < 1e-9,
                "row {i}: ({}, {}) vs ({bx}, {by})",
                xs[i],
                ys[i]
            );
        }
    }

    #[test]
    fn mavexplorer_graphs_bundled() {
        use super::*;
        for xml in MAVEXPLORER_FILES {
            assert!(!parse_mavgraphs(xml).is_empty(), "a bundled file reads");
        }
        let m = mavexplorer();
        assert!(m.len() > 300, "{}", m.len());
        assert!(m.iter().all(|p| p.name.starts_with("MAVExplorer/")));
        let mut names: Vec<&str> = m.iter().map(|p| p.name.as_str()).collect();
        names.dedup();
        assert_eq!(names.len(), m.len(), "sorted, each name once");
        // A name in two files keeps both expressions, to use whichever fits.
        let lane1 = m.iter().find(|p| p.name == "MAVExplorer/EKF2/Mag Innovations Lane1").unwrap();
        assert!(!lane1.spec.is_empty());
        // The same graph from a copied file is recognized; a changed one is not.
        let copy = parse_mavgraphs(MAVEXPLORER_FILES[2]).remove(0);
        assert!(same_as_bundled(&copy, &m));
        assert!(!same_as_bundled(&Preset { spec: "ATT.Roll".into(), ..copy.clone() }, &m));
    }

    /// Every correction still finds its mistake in the bundled files (when one doesn't,
    /// MAVProxy has fixed it: drop the correction), and the corrected graphs parse, with
    /// only functions Strake has.
    #[test]
    fn upstream_corrections_still_needed_and_parse() {
        use super::*;
        for (from, _) in upstream_corrections() {
            assert!(MAVEXPLORER_FILES.iter().any(|x| x.contains(&from)), "fixed upstream: {from}");
        }
        let m = mavexplorer();
        for name in [
            "MAVExplorer/Sensors/Accelerometer/AccelX lowpass Temp",
            "MAVExplorer/Sensors/Accelerometer/AccelZ lowpass Temp",
            "MAVExplorer/Sensors/Gyroscope/GyroY lowpass Temp",
            "MAVExplorer/Flow/GPS vel body",
        ] {
            let p = m.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("{name}"));
            for line in p.spec.lines() {
                assert!(!line.contains("IMU[3]") && !line.contains("gps_vel_body"), "{line}");
                for (e, _) in expr::split_graph_spec(line) {
                    assert!(crate::custom::parse(&e).is_ok_and(|x| x.functions_known()), "{name}: {e}");
                }
            }
        }
        // A copy of the files as MAVProxy has them is still recognized as the bundled graphs.
        let flow = parse_mavgraphs(MAVEXPLORER_FILES[3]).into_iter().find(|p| p.name == "Flow/GPS vel body").unwrap();
        assert!(flow.spec.contains("gps_vel_body") && same_as_bundled(&flow, &m));
    }

    #[test]
    fn common_graphs_are_built_in_presets() {
        for (label, names) in super::COMMON {
            for n in *names {
                assert!(super::BUILTIN.iter().any(|(b, _)| b == n), "{label}: no preset {n}");
            }
        }
    }

    #[test]
    fn saved_presets_round_trip() {
        use super::*;
        let spec = spec_of([
            ("ATT.DesRoll - ATT.Roll".to_string(), false),
            ("where(BAT.Curr, GPS.Status >= 3)".to_string(), true),
            ("ATT.DesRoll-ATT.Roll".to_string(), false),
        ]);
        assert_eq!(spec, "ATT.DesRoll-ATT.Roll where(BAT.Curr,GPS.Status>=3):2");
        let cond = spec_of([("GPS.Alt{GPS.Status >= 3 and GPS.NSats >= 6}".to_string(), false)]);
        assert_eq!(expr::split_graph_spec(&cond), [("GPS.Alt{GPS.Status>=3&&GPS.NSats>=6}".to_string(), false)]);
        assert!(expr::parse(&cond).is_ok());
        assert_eq!(
            expr::split_graph_spec(&spec),
            [("ATT.DesRoll-ATT.Roll".to_string(), false), ("where(BAT.Curr,GPS.Status>=3)".to_string(), true)]
        );
        let dir = std::env::temp_dir().join(format!("strake-presets-test-{}", std::process::id()));
        let file = dir.join(SAVED_FILE);
        let p = |name: &str, spec: &str| Preset {
            name: name.into(),
            spec: spec.into(),
            description: "a <b> & \"c\"".into(),
            show_spectrum: false,
            saved: true,
        };
        edit_saved(&file, None, Some(p("Mine/One", &spec))).unwrap();
        edit_saved(&file, None, Some(p("Mine/Two", "GPS.Spd"))).unwrap();
        edit_saved(&file, None, Some(p("Mine/One", "GPS.Alt"))).unwrap();
        let got = parse_mavgraphs(&std::fs::read_to_string(&file).unwrap());
        let names: Vec<_> = got.iter().map(|p| (p.name.as_str(), p.spec.as_str())).collect();
        assert_eq!(names, [("Mine/Two", "GPS.Spd"), ("Mine/One", "GPS.Alt")]);
        assert_eq!(got[0].description, "a <b> & \"c\"");
        edit_saved(&file, Some("Mine/Two"), None).unwrap();
        assert_eq!(parse_mavgraphs(&std::fs::read_to_string(&file).unwrap()).len(), 1);
        // A file that is not presets is left alone.
        std::fs::write(&file, "<graphs><graph oops").unwrap();
        assert!(edit_saved(&file, None, Some(p("Mine/Three", "GPS.Spd"))).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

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

    /// Motors on outputs 9 to 12 (a Cube's AUX outputs), not in order, with one not logged.
    #[test]
    fn the_motors_preset_follows_servo_functions() {
        use logcore::{Column, FieldMeta, Log, LogFormat, MsgTable, Param};
        let log = |format, table: &str, fields: &[&str], functions: &[(u8, f64)]| {
            let mut log = Log::new(format);
            let field = |f: &&str| FieldMeta { name: f.to_string(), ..Default::default() };
            log.messages.insert(
                table.into(),
                MsgTable {
                    name: table.into(),
                    base: table.into(),
                    instance: None,
                    fields: fields.iter().map(field).collect(),
                    columns: vec![Column::Num(vec![1.0]); fields.len()],
                    time: vec![0.0],
                },
            );
            for (ch, f) in functions {
                let name = format!("SERVO{ch}_FUNCTION");
                log.params.insert(name.clone(), Param { name, value: *f, default: None, history: vec![] });
            }
            log
        };
        let aux = [(1, 0.0), (9, 34.0), (10, 33.0), (11, 35.0), (12, 36.0)];
        let bin = log(LogFormat::DataFlashBin, "RCOU", &["C1", "C9", "C10", "C11"], &aux);
        let p = super::motors(&bin).unwrap();
        assert_eq!(p.resolve(&bin), Some("RCOU.C10 RCOU.C9 RCOU.C11"));
        assert!(p.description.contains("Motor1 on output 10, Motor2 on output 9"), "{}", p.description);
        let menu = super::applicable(&[], &bin);
        assert_eq!((menu.groups[0].0.as_str(), menu.groups[0].1[0].name.as_str()), ("RC", "Motors"));

        let tlog = |fields: &[&str]| log(LogFormat::Tlog, "SERVO_OUTPUT_RAW", fields, &aux);
        let one_port = tlog(&["servo9_raw", "servo10_raw"]);
        let spec = super::motors(&one_port).unwrap().spec;
        assert_eq!(spec, "SERVO_OUTPUT_RAW.servo10_raw SERVO_OUTPUT_RAW.servo9_raw");
        // Its port is 1, so its columns are outputs 17 and up.
        assert!(super::motors(&tlog(&["port", "servo9_raw"])).is_none());

        // Output 17 isn't in a .tlog without port 1: servo1_raw is output 1.
        let high = log(LogFormat::Tlog, "SERVO_OUTPUT_RAW", &["servo1_raw"], &[(17, 33.0)]);
        assert!(super::motors(&high).is_none());

        assert!(super::motors(&log(LogFormat::DataFlashBin, "RCOU", &["C1"], &[(1, 4.0)])).is_none());

        // What the motors are differs by vehicle and frame.
        let spec = |vehicle, params: &[(&str, f64)], functions: &[(u8, f64)]| {
            let mut log =
                log(LogFormat::DataFlashBin, "RCOU", &["C1", "C2", "C3", "C4", "C5", "C6", "C7", "C8"], functions);
            log.vehicle = vehicle;
            for (n, v) in params {
                log.params
                    .insert(n.to_string(), Param { name: n.to_string(), value: *v, default: None, history: vec![] });
            }
            super::motors(&log).map(|p| p.spec)
        };
        use logcore::VehicleType::{Copter, Plane, Rover};
        let boat = spec(Rover, &[("FRAME_CLASS", 2.0)], &[(1, 74.0), (3, 73.0)]);
        assert_eq!(boat.as_deref(), Some("RCOU.C3 RCOU.C1"));
        // An omni rover: its FRAME_CLASS isn't a copter's.
        assert_eq!(spec(Rover, &[("FRAME_CLASS", 7.0)], &[(1, 39.0)]).as_deref(), Some("RCOU.C1"));
        let quadplane = [("Q_ENABLE", 1.0), ("Q_FRAME_CLASS", 1.0)];
        let functions = [(1, 4.0), (3, 70.0), (5, 33.0), (6, 34.0), (7, 160.0)];
        assert_eq!(spec(Plane, &quadplane, &functions).as_deref(), Some("RCOU.C5 RCOU.C6 RCOU.C7 RCOU.C3"));
        let heli = [(1, 33.0), (2, 34.0), (3, 35.0), (4, 36.0), (7, 32.0), (8, 31.0)];
        assert_eq!(spec(Copter, &[("FRAME_CLASS", 6.0)], &heli).as_deref(), Some("RCOU.C8 RCOU.C7"));
        let tri = [(1, 33.0), (2, 34.0), (4, 36.0), (7, 39.0)];
        assert_eq!(spec(Copter, &[("FRAME_CLASS", 7.0)], &tri).as_deref(), Some("RCOU.C1 RCOU.C2 RCOU.C4"));
        let coax = [(1, 33.0), (4, 36.0), (5, 37.0), (6, 38.0)];
        assert_eq!(spec(Copter, &[("FRAME_CLASS", 9.0)], &coax).as_deref(), Some("RCOU.C5 RCOU.C6"));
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
            saved: false,
        };
        assert_eq!(p.resolve(&log), Some("abs(ATT.Roll)"));
    }
}
