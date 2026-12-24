//! Tests over the SITL logs in `testdata/logs`: each is loaded as the app loads it and
//! summed up in text that `testdata/expected` holds, so a change to what a parser reads, to
//! the presets a log offers or to the Info pane's checks shows as a diff. After a change
//! that is meant, `STRAKE_BLESS=1 cargo test -p strake test_logs` writes the new text; read
//! the diff before committing it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use logcore::Log;

pub(crate) fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

/// Every test log, by file name.
pub(crate) fn logs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir().join("logs"))
        .expect("testdata/logs")
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file())
        .collect();
    v.sort();
    assert!(v.len() >= 7, "testdata/logs is missing files: {v:?}");
    v
}

pub(crate) fn load(path: &Path) -> Log {
    crate::load::load(path, tlog::Dialect::bundled()).unwrap_or_else(|e| panic!("{}: {e:#}", path.display()))
}

/// FNV-1a: stable across platforms and Rust versions, unlike `DefaultHasher`.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

fn nums(v: &[f64]) -> String {
    v.iter().map(|x| format!("{x:?},")).collect()
}

/// A column's values, however the parser holds them (a column's `Debug` names its variant,
/// which two readers may choose differently for the same values).
fn values(c: &logcore::Column) -> String {
    use logcore::Column;
    match c.resolved() {
        Column::Str(v) => format!("{v:?}"),
        Column::Array { data, width } => {
            format!("{width}:{}", nums(&data.iter().map(|&x| f64::from(x)).collect::<Vec<_>>()))
        }
        c => nums(&c.as_num().unwrap_or_default()),
    }
}

/// What a parser read: everything but the file's own name, size and format, which differ
/// between a log and its text conversion. Values are hashed per message, so a diff names
/// the messages that changed.
fn contents(log: &Log) -> String {
    let mut s = String::new();
    let o = &mut s;
    writeln!(o, "vehicle: {}  firmware: {:?}  board: {:?}", log.vehicle.label(), log.firmware, log.board).unwrap();
    writeln!(o, "time: {:.6} .. {:.6}  utc offset: {:?}", log.t_min, log.t_max, log.utc_offset).unwrap();
    for w in &log.warnings {
        writeln!(o, "warning: {w}").unwrap();
    }
    writeln!(o, "\n## Messages ({})", log.messages.len()).unwrap();
    for t in log.messages.values() {
        let names: Vec<&str> = t.fields.iter().map(|f| f.name.as_str()).collect();
        let values = format!("{}{}", nums(&t.time), t.columns.iter().map(|c| values(c) + ";").collect::<String>());
        writeln!(o, "{} rows={} {:016x} [{}]", t.name, t.len(), hash(&values), names.join(",")).unwrap();
    }
    writeln!(o, "\n## Parameters ({})", log.params.len()).unwrap();
    let all: String = log
        .params
        .values()
        .map(|p| {
            let history: String = p.history.iter().map(|&(t, v)| format!("{t:?}:{v:?},")).collect();
            format!("{}={:?} {history}|", p.name, p.value)
        })
        .collect();
    writeln!(o, "all: {:016x}", hash(&all)).unwrap();
    for c in &log.param_changes {
        let auto = if c.automatic { " (auto)" } else { "" };
        writeln!(o, "{:.3} {} {:?} -> {:?}{auto}", c.time, c.name, c.old, c.new).unwrap();
    }
    writeln!(o, "\n## Modes").unwrap();
    for m in &log.modes {
        writeln!(o, "{:.3} {} ({}) reason {:?}", m.time, m.name, m.num, m.reason).unwrap();
    }
    writeln!(o, "\n## Events").unwrap();
    for e in &log.events {
        writeln!(o, "{:.3} {:?} {}", e.time, e.kind, e.desc).unwrap();
    }
    writeln!(o, "\n## Text").unwrap();
    for t in &log.text {
        writeln!(o, "{:.3} {:?} {}", t.time, t.severity, t.text).unwrap();
    }
    writeln!(o, "\n## Plans").unwrap();
    for k in logcore::PlanKind::ALL {
        for m in log.plans.get(k) {
            let items: String = m
                .items
                .iter()
                .map(|i| {
                    format!(
                        "{} {} {} {}|",
                        i.seq,
                        i.cmd,
                        i.frame,
                        nums(&[i.params[0], i.params[1], i.params[2], i.params[3], i.lat, i.lon, i.alt])
                    )
                })
                .collect();
            writeln!(o, "{} {:.3} {:016x} items={}", k.slug(), m.time, hash(&items), m.items.len()).unwrap();
        }
    }
    writeln!(o, "mission progress: {:?}", log.mission_seq).unwrap();
    s
}

/// What the app shows about a log beyond its data: the Info pane's checks and summary, and
/// the presets offered with whether each plots.
fn analysis(log: &Log) -> String {
    let mut s = String::new();
    let o = &mut s;
    let r = crate::diagnostics::analyze(log);
    writeln!(o, "\n## Info").unwrap();
    for h in &r.health {
        let t = h.time.map(|t| format!("{t:.1}")).unwrap_or_default();
        writeln!(o, "{:?} {} {t} {}", h.severity, h.category, h.summary).unwrap();
    }
    for x in &r.sensors {
        writeln!(o, "sensor {x:?}").unwrap();
    }
    for x in &r.serials {
        writeln!(o, "serial {x:?}").unwrap();
    }
    for x in &r.servos {
        writeln!(o, "servo {x:?}").unwrap();
    }
    let f = &r.flight;
    let r1 = |v: Option<f64>| v.map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into());
    writeln!(
        o,
        "flight: armed {:.0} s, {:.0} m, max alt {}, max speed {}, battery {}..{} V {} mAh, sats {:?}, hdop {}",
        f.armed_s,
        f.distance_m,
        r1(f.max_alt_m),
        r1(f.max_speed_ms),
        r1(f.batt_min_v),
        r1(f.batt_max_v),
        r1(f.batt_mah.map(f64::round)),
        f.gps_sats,
        r1(f.gps_min_hdop),
    )
    .unwrap();
    writeln!(o, "\n## PID review (armed only)").unwrap();
    use crate::pid_review as pid;
    for (lp, axis) in [pid::Loop::Rate, pid::Loop::Angle].into_iter().flat_map(|l| pid::Axis::ALL.map(|a| (l, a))) {
        let Some((src, time, des, act)) = pid::extract_axis(log, axis, lp) else { continue };
        let allowed = pid::allowed_spans(log, true, &[]);
        for (t0, t1, gains) in pid::segments(log, axis, src, None) {
            let r = match pid::estimate_step_response(time, &des, &act, (t0, t1), &allowed, crate::tool_hints::fast_rate_logging(log), lp) {
                Ok(s) => format!(
                    "rise {} ms, settle {} ms, overshoot {:.1}%, final {}, bandwidth {} Hz, coherence {:.2}, {} × {:.1} s at {:.0} Hz",
                    r1(s.rise_ms),
                    r1(s.settling_ms),
                    s.overshoot_pct,
                    s.final_value.map(|v| format!("{v:.3}")).unwrap_or_else(|| "-".into()),
                    r1(s.bandwidth_hz),
                    s.mean_coherence,
                    s.windows,
                    s.window_s,
                    s.rate_hz,
                ),
                Err(e) => e,
            };
            writeln!(o, "{} {src} {t0:.1}–{t1:.1} {gains}: {r}", axis.label()).unwrap();
        }
    }
    writeln!(o, "\n## Presets").unwrap();
    let presets = crate::presets::builtin_and_bundled();
    let shown = crate::presets::applicable(&presets, log);
    let mut errors = Vec::new();
    for (group, items) in &shown.groups {
        for item in items {
            let status = preset_status(log, &item.spec);
            if status.starts_with("ERROR") {
                errors.push(format!("{group}/{}: {status}", item.name));
            }
            writeln!(o, "{} = {}  {status}", item.full_name, item.spec).unwrap();
        }
    }
    writeln!(o, "no samples: {}", shown.no_samples).unwrap();
    assert!(errors.is_empty(), "presets offered for {} fail to plot:\n{}", log.vehicle.label(), errors.join("\n"));
    s
}

/// Whether every series of a preset plots: "ok", "empty" for a series with no finite
/// value (a sensor the vehicle hasn't got), or the first error.
fn preset_status(log: &Log, spec: &str) -> String {
    let mut empty = Vec::new();
    for (e, _) in expr::split_graph_spec(spec) {
        match crate::custom::parse(&e).and_then(|x| expr::eval(log, &x)) {
            Ok(s) if s.values.iter().any(|v| v.is_finite()) => {}
            Ok(_) => empty.push(e),
            Err(err) => return format!("ERROR {e}: {err}"),
        }
    }
    if empty.is_empty() {
        "ok".into()
    } else {
        format!("empty: {}", empty.join(" "))
    }
}

/// `got` against `testdata/expected/NAME.txt`, or written there with `STRAKE_BLESS=1`.
fn check(name: &str, got: &str) {
    let path = dir().join("expected").join(format!("{name}.txt"));
    if std::env::var_os("STRAKE_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    if want != got {
        let first = want
            .lines()
            .zip(got.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(want.lines().count().min(got.lines().count()));
        let line = |s: &str| s.lines().nth(first).unwrap_or("(end)").to_string();
        panic!(
            "{name}: differs from {} from line {} on\n  expected: {}\n  got:      {}\n\
             If the change is meant, run STRAKE_BLESS=1 cargo test -p strake test_logs and read the diff.",
            path.display(),
            first + 1,
            line(&want),
            line(got)
        );
    }
}

/// Each log reads as it did, and the app's presets and checks on it are unchanged.
#[test]
fn test_logs_read_as_expected() {
    for path in logs() {
        let log = load(&path);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        check(&name, &format!("{}{}", contents(&log), analysis(&log)));
    }
}

/// A DataFlash log converted to text reads as the binary log does, and converts back to the
/// same records.
#[test]
fn test_logs_text_round_trip() {
    for path in logs().into_iter().filter(|p| p.extension().is_some_and(|e| e == "bin")) {
        let data = std::fs::read(&path).unwrap();
        let text = dataflash::bin_to_text(&data);
        let from_text = dataflash::parse_text(text.as_bytes()).unwrap();
        let mut bin = dataflash::parse_bin(&data).unwrap();
        // The binary log ends mid-record: its text conversion has nothing to skip.
        bin.warnings.clear();
        assert!(from_text.warnings.is_empty(), "{}: {:?}", path.display(), from_text.warnings);
        let (a, b) = (contents(&bin), contents(&from_text));
        if a != b {
            let only =
                |x: &str, y: &str| x.lines().filter(|l| !y.lines().any(|m| m == *l)).collect::<Vec<_>>().join("\n");
            panic!(
                "{}: text reads differently\nonly from binary:\n{}\nonly from text:\n{}",
                path.display(),
                only(&a, &b),
                only(&b, &a)
            );
        }
        let (back, bad) = dataflash::text_to_bin(&text).unwrap();
        assert_eq!(bad, 0, "{}", path.display());
        assert!(dataflash::bin_to_text(&back) == text, "{}: binary → text → binary → text changed", path.display());
    }
}

/// A message exported as CSV (`strake-dump copter.bin RCOU`) reads back at the log's own
/// times, with the same values: plotted together, the two line up.
#[test]
fn test_logs_csv_export_lines_up() {
    let logs = dir().join("logs");
    let bin = load(&logs.join("copter.bin"));
    let csv = load(&logs.join("copter-rcou.csv"));
    let (a, b) = (&bin.messages["RCOU"], &csv.messages[csvlog::MESSAGE]);
    assert_eq!(a.time, b.time);
    for f in &a.fields {
        if f.name == "TimeUS" {
            continue;
        }
        assert_eq!(a.num(&f.name), b.num(&f.name), "RCOU.{}", f.name);
    }
}
