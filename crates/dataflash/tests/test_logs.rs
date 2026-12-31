//! The SITL logs in `testdata/logs`: slicing and anonymizing keep what docs/exports.md says
//! they keep, and a damaged copy reads without a panic and, cut short, as much of the log
//! as it holds.

use std::path::{Path, PathBuf};

use logcore::{Log, PlanKind};

fn bins() -> Vec<(String, Vec<u8>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs");
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("testdata/logs")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "bin"))
        .collect();
    v.sort();
    assert_eq!(v.len(), 5, "copter, copter-pid, plane, plane-sysid and rover .bin in {}", dir.display());
    v.into_iter().map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&p).unwrap())).collect()
}

fn bin(name: &str) -> Vec<u8> {
    bins().into_iter().find(|(n, _)| n == name).unwrap().1
}

/// A table's values, every column (strings included), row by row.
fn rows(log: &Log, msg: &str) -> Vec<String> {
    let t = &log.messages[msg];
    (0..t.len())
        .map(|r| {
            let cells: Vec<String> = t
                .columns
                .iter()
                .map(|c| match c.resolved() {
                    logcore::Column::Str(v) => v[r].clone(),
                    logcore::Column::Array { data, width } => format!("{:?}", &data[r * width..(r + 1) * width]),
                    c => format!("{:?}", c.as_num().unwrap()[r]),
                })
                .collect();
            format!("{:?} {}", t.time[r], cells.join(","))
        })
        .collect()
}

/// The time the log's mode changed to `name` the `nth` time.
fn mode_start(log: &Log, name: &str) -> f64 {
    log.modes.iter().find(|m| m.name == name).unwrap_or_else(|| panic!("no {name}")).time
}

/// A parameter's value at `t`: its last logged value at or before it.
fn param_at(log: &Log, name: &str, t: f64) -> Option<f64> {
    log.params[name].history.iter().take_while(|(pt, _)| *pt <= t).last().map(|&(_, v)| v)
}

#[test]
fn slice_keeps_range_and_context() {
    let data = bin("copter.bin");
    let full = dataflash::parse_bin(&data).unwrap();
    // Most of the AUTO leg: after the second mission upload and a parameter change.
    let (t0, t1) = (mode_start(&full, "AUTO") + 2.0, mode_start(&full, "RTL"));
    let (out, report) = dataflash::slice(&data, t0, t1).unwrap();
    assert!(report.in_range > 0 && report.context > 0 && report.dropped > 0, "{report:?}");
    let s = dataflash::parse_bin(&out).unwrap();

    // The records in the range, all of them, and no others.
    for msg in ["ATT", "RATE", "IMU[0]", "GPS", "BAT"] {
        let want: Vec<String> = rows(&full, msg)
            .into_iter()
            .zip(&full.messages[msg].time)
            .filter(|(_, &t)| t >= t0 && t <= t1)
            .map(|(r, _)| r)
            .collect();
        assert!(!want.is_empty(), "{msg}");
        assert_eq!(rows(&s, msg), want, "{msg}");
    }
    // Firmware and board, from the boot messages.
    assert_eq!((&s.firmware, &s.board, s.vehicle), (&full.firmware, &full.board, full.vehicle));
    // Parameters logged up to its end, at their values then.
    for p in full.params.values() {
        match param_at(&full, &p.name, t1) {
            Some(v) => assert_eq!(param_at(&s, &p.name, t1), Some(v), "{}", p.name),
            None => assert!(!s.params.contains_key(&p.name), "{} logged only after the slice", p.name),
        }
    }
    // Every mission, fence and rally version logged up to its end.
    for k in PlanKind::ALL {
        let want: Vec<_> = full.plans.get(k).iter().filter(|m| m.time <= t1).map(|m| &m.items).collect();
        let got: Vec<_> = s.plans.get(k).iter().map(|m| &m.items).collect();
        assert_eq!(got, want, "{k:?}");
    }
    assert_eq!(s.plans.get(PlanKind::Mission).len(), 2, "both mission versions");
    // The mode, arming state and EKF origin at its start.
    let mode = full.modes.iter().take_while(|m| m.time <= t0).last().unwrap();
    assert_eq!(s.modes.first().map(|m| m.name.as_str()), Some(mode.name.as_str()));
    assert!(s.modes.first().unwrap().time <= t0);
    let armed = |l: &Log| l.events.iter().any(|e| matches!(e.kind, logcore::EventKind::Arm));
    assert!(armed(&s), "armed at the start: {:?}", s.events);
    assert!(s.messages.contains_key("ORGN[0]") || s.messages.contains_key("ORGN"), "EKF origin");
}

/// Anonymizing moves every position by one offset (so distances keep), shifts altitudes,
/// rewrites location parameters, and leaves everything else as it was.
#[test]
fn anonymize_moves_positions_only() {
    let data = bin("copter.bin");
    let full = dataflash::parse_bin(&data).unwrap();
    let (out, report) = dataflash::anonymize(&data, (51.5, -0.12), 123.0).unwrap();
    assert!(report.positions_moved > 0, "{report:?}");
    // Zeroed: only what gives the geoid height or the true altitude away.
    let ground_pressures = ["BARO1_GND_PRESS", "BARO2_GND_PRESS"];
    let mut zeroed = report.zeroed_fields.clone();
    zeroed.sort();
    assert_eq!(zeroed, [&ground_pressures[..], &["GPA.AEl"]].concat());
    let a = dataflash::parse_bin(&out).unwrap();

    let col = |l: &Log, m: &str, f: &str| l.messages[m].num(f).unwrap().into_owned();
    let (lat0, lng0) = (col(&full, "GPS", "Lat"), col(&full, "GPS", "Lng"));
    let (lat1, lng1) = (col(&a, "GPS", "Lat"), col(&a, "GPS", "Lng"));
    assert!(lat1.iter().all(|l| (l - 51.5).abs() < 0.01), "moved to the new origin");
    // Distances between fixes within 0.2 m, as docs/exports.md says.
    let dist = |la1: f64, lo1: f64, la2: f64, lo2: f64| {
        let (p1, p2) = (la1.to_radians(), la2.to_radians());
        let h = ((p2 - p1) / 2.0).sin().powi(2) + p1.cos() * p2.cos() * ((lo2 - lo1).to_radians() / 2.0).sin().powi(2);
        2.0 * 6_371_000.0 * h.sqrt().asin()
    };
    let n = lat0.len();
    for (i, j) in [(0, n - 1), (0, n / 2), (n / 3, 2 * n / 3)] {
        let (d0, d1) = (dist(lat0[i], lng0[i], lat0[j], lng0[j]), dist(lat1[i], lng1[i], lat1[j], lng1[j]));
        assert!((d0 - d1).abs() < 0.2, "fixes {i}..{j}: {d0} m became {d1} m");
    }
    // Absolute altitudes shifted by the offset.
    let (alt0, alt1) = (col(&full, "GPS", "Alt"), col(&a, "GPS", "Alt"));
    assert!(alt0.iter().zip(&alt1).all(|(x, y)| (y - x - 123.0).abs() < 0.02), "GPS.Alt shifted");
    // Mission, fence and rally items moved with the track.
    for k in PlanKind::ALL {
        for (m0, m1) in full.plans.get(k).iter().zip(a.plans.get(k)) {
            for (i0, i1) in m0.items.iter().zip(&m1.items) {
                if i0.lat != 0.0 {
                    assert!((i1.lat - 51.5).abs() < 0.01, "{k:?} item {} not moved: {}", i0.seq, i1.lat);
                }
            }
        }
    }
    // Location parameters rewritten.
    assert!(report.params_changed.iter().any(|p| p == "SIM_OPOS_LAT"), "{:?}", report.params_changed);
    assert!((a.params["SIM_OPOS_LAT"].value - 51.5).abs() < 0.01);
    // Everything without a position as it was.
    for msg in ["ATT", "RATE", "IMU[0]", "BAT", "RCOU", "ISBD"] {
        assert_eq!(rows(&a, msg), rows(&full, msg), "{msg}");
    }
    // The text too, but for the board's ID (in SITL, 32 hex digits: the computer's machine-id).
    let is_id = |t: &str| t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit());
    assert_eq!(full.text.iter().filter(|t| is_id(&t.text)).count(), 1);
    let want: Vec<String> =
        full.text.iter().map(|t| if is_id(&t.text) { "0".repeat(32) } else { t.text.clone() }).collect();
    assert_eq!(a.text.iter().map(|t| &t.text).collect::<Vec<_>>(), want.iter().collect::<Vec<_>>());
    for p in full.params.values() {
        if ground_pressures.contains(&p.name.as_str()) {
            assert!(p.value != 0.0 && a.params[&p.name].history.iter().all(|h| h.1 == 0.0), "{}", p.name);
        } else if !report.params_changed.contains(&p.name) {
            assert_eq!(a.params[&p.name].history, p.history, "{}", p.name);
        }
    }
}

/// A write that fails part way (a full disk) is an error, not a shorter log.
/// No record of an anonymized log holds the place flown, whatever its fields are called: no
/// two numbers in one are the original latitude and longitude, in degrees or degrees * 1e7.
/// And no absolute altitude is left as it was, which would give the altitude offset away.
#[test]
fn anonymize_leaves_no_original_position_in_any_field() {
    for (name, data) in bins() {
        let full = dataflash::parse_bin(&data).unwrap();
        let (out, _) = dataflash::anonymize(&data, (51.5, -0.12), 123.0).unwrap();
        let a = dataflash::parse_bin(&out).unwrap();
        let col = |l: &Log, m: &str, f: &str| l.messages[m].num(f).unwrap().into_owned();
        let (lat, lng) = (col(&full, "POS", "Lat"), col(&full, "POS", "Lng"));
        let (lat, lng) = (lat[lat.len() / 2], lng[lng.len() / 2]);
        assert!(lat.abs() > 1.0 && lng.abs() > 1.0, "{name}: flown at {lat}, {lng}");
        let is = |v: f64, x: f64| (v - x).abs() < 0.05 || (v * 1e-7 - x).abs() < 0.05;
        // The search finds them in the log as flown.
        let found = |l: &Log| -> Vec<String> {
            let mut hits = Vec::new();
            for (msg, t) in &l.messages {
                let cols: Vec<_> = t.columns.iter().filter_map(|c| c.as_num()).collect();
                let hit = |r: usize| cols.iter().any(|c| is(c[r], lat)) && cols.iter().any(|c| is(c[r], lng));
                if (0..t.len()).any(hit) {
                    hits.push(msg.clone());
                }
            }
            hits
        };
        assert!(found(&full).iter().any(|m| m == "POS"), "{name}: {:?}", found(&full));
        assert_eq!(found(&a), Vec::<String>::new(), "{name}: the original position survived");

        let mut checked = 0;
        for (msg, f) in [("BARO", "AltAMSL"), ("XKF1", "OH"), ("NKF1", "OH"), ("ORGN", "Alt")] {
            for (m, t) in full.messages.iter().filter(|(_, t)| t.base == msg && t.has_num(f)) {
                let ground = if msg == "BARO" { col(&full, m, "Alt") } else { vec![0.0; t.len()] };
                for ((x, y), g) in col(&full, m, f).iter().zip(col(&a, m, f)).zip(ground) {
                    // (0, or no more than the height above the ground: not absolute)
                    let want = if *x == 0.0 || (x - g).abs() < 0.01 { *x } else { x + 123.0 };
                    assert!((y - want).abs() < 0.02, "{name}: {m}.{f} {x} became {y}, not {want}");
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "{name}: no altitudes to check");
        // GPS.Alt less the height above the ellipsoid is the geoid height, which places the log.
        for (m, t) in a.messages.iter().filter(|(_, t)| t.base == "GPA") {
            for f in ["AEl", "Und"].into_iter().filter(|f| t.has_num(f)) {
                assert!(col(&a, m, f).iter().all(|v| *v == 0.0), "{name}: {m}.{f} survived");
            }
        }
    }
}

#[test]
fn anonymize_reports_a_failed_write() {
    struct Full(usize);
    impl std::io::Write for Full {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.checked_sub(b.len()).ok_or(std::io::ErrorKind::StorageFull)?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let data = bin("copter.bin");
    let e = dataflash::anonymize_to(&data, (51.5, -0.12), 123.0, &mut Full(data.len() / 2)).unwrap_err();
    assert!(matches!(&e, dataflash::Error::Io(e) if e.kind() == std::io::ErrorKind::StorageFull), "{e}");
}

/// No position of the mission, fence, rally points or track is left anywhere in the file,
/// under any message (the board's storage, logged as `FILE`, holds the plans too).
#[test]
fn anonymized_logs_hold_no_original_position() {
    for name in ["copter.bin", "plane.bin", "rover.bin", "copter-pid.bin", "plane-sysid.bin"] {
        let data = bin(name);
        let full = dataflash::parse_bin(&data).unwrap();
        let (out, _) = dataflash::anonymize(&data, (51.5, -0.12), 123.0).unwrap();
        let e7 = |v: f64| ((v * 1e7).round() as i32).to_le_bytes();
        let mut pairs: std::collections::HashSet<[u8; 8]> = std::collections::HashSet::new();
        let mut add = |lat: f64, lon: f64| {
            if lat != 0.0 && lon != 0.0 {
                pairs.insert([e7(lat), e7(lon)].concat().try_into().unwrap());
            }
        };
        for k in PlanKind::ALL {
            full.plans.get(k).iter().flat_map(|m| &m.items).for_each(|i| add(i.lat, i.lon));
        }
        for t in full.messages.values().filter(|t| t.base == "GPS") {
            let (lat, lon) = (t.num("Lat").unwrap(), t.num("Lng").unwrap());
            lat.iter().zip(lon.iter()).for_each(|(&a, &o)| add(a, o));
        }
        assert!(!pairs.is_empty(), "{name}");
        let left = |d: &[u8]| d.windows(8).filter(|w| pairs.contains(*w)).count();
        assert!(left(&data) > 0, "{name}: the search finds them in the original");
        assert_eq!(left(&out), 0, "{name}");
    }
}

/// A tiny deterministic generator, so a failure can be run again.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

/// Every value of every table, decoded as the app would when plotting them all.
fn read_all(log: &Log) {
    for t in log.messages.values() {
        for c in &t.columns {
            std::hint::black_box(c.resolved());
        }
    }
}

/// A column's first `n` values, comparable bit for bit (NaN included).
#[derive(PartialEq, Debug)]
enum Head<'a> {
    Num(Vec<u64>),
    Str(&'a [String]),
    Arr(&'a [f32]),
}

fn head(c: &logcore::Column, n: usize) -> Head<'_> {
    match c.resolved() {
        logcore::Column::Str(v) => Head::Str(&v[..n]),
        logcore::Column::Array { data, width } => Head::Arr(&data[..n * width]),
        c => Head::Num(c.as_num().unwrap()[..n].iter().map(|v| v.to_bits()).collect()),
    }
}

/// A log cut short reads as the original does up to the cut: every table's rows are the
/// original's first rows.
#[test]
fn cut_short_reads_as_far_as_it_goes() {
    for (name, data) in bins() {
        let full = dataflash::parse_bin(&data).unwrap();
        let mut rng = Lcg(7);
        for _ in 0..6 {
            let cut = data.len() / 10 + rng.next(data.len() * 9 / 10);
            let part = dataflash::parse_bin(&data[..cut]).unwrap_or_else(|e| panic!("{name} cut at {cut}: {e}"));
            for (msg, t) in &part.messages {
                let want = &full.messages[msg];
                let n = t.len();
                assert!(n <= want.len(), "{name} cut at {cut}: {msg} has more rows");
                assert!(t.time[..] == want.time[..n], "{name} cut at {cut}: {msg} times differ before the cut");
                for (k, (a, b)) in t.columns.iter().zip(&want.columns).enumerate() {
                    assert!(
                        head(a, n) == head(b, n),
                        "{name} cut at {cut}: {msg}.{} differs before the cut",
                        t.fields[k].name
                    );
                }
            }
        }
    }
}

/// Garbled bytes and zeroed blocks: no panic, whatever is left reads.
#[test]
fn damaged_logs_read_without_panic() {
    for (name, data) in bins() {
        let mut rng = Lcg(11);
        for round in 0..8 {
            let mut d = data.clone();
            match round % 3 {
                0 => {
                    for _ in 0..200 {
                        let i = rng.next(d.len());
                        d[i] = rng.next(256) as u8;
                    }
                }
                1 => {
                    let a = rng.next(d.len());
                    let n = (4096 + rng.next(60000)).min(d.len() - a);
                    d[a..a + n].fill(0);
                }
                _ => {
                    // Formats damaged: FMT records' bodies.
                    let fmts: Vec<usize> =
                        d.windows(3).enumerate().filter(|(_, w)| w == &[0xa3, 0x95, 0x80]).map(|(i, _)| i).collect();
                    for _ in 0..20 {
                        let i = fmts[rng.next(fmts.len())] + 3 + rng.next(86);
                        if i < d.len() {
                            d[i] = rng.next(256) as u8;
                        }
                    }
                }
            }
            if let Ok(log) = dataflash::parse_bin(&d) {
                read_all(&log);
            }
            // The text conversion of a damaged log reads too.
            let text = dataflash::bin_to_text(&d);
            if let Ok(log) = dataflash::parse_text(text.as_bytes()) {
                read_all(&log);
            }
            eprintln!("{name} round {round}: read");
        }
    }
}
