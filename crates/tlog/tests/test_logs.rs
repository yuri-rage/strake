//! The SITL telemetry logs in `testdata/logs`: slicing keeps what docs/exports.md says it
//! keeps, and a damaged copy reads without a panic and, cut short, as much as it holds.

use std::path::{Path, PathBuf};

use logcore::{Log, PlanKind};

fn tlogs() -> Vec<(String, Vec<u8>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs");
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("testdata/logs")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "tlog"))
        .collect();
    v.sort();
    assert_eq!(v.len(), 3, "copter, plane and rover .tlog in {}", dir.display());
    v.into_iter().map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&p).unwrap())).collect()
}

fn parse(data: &[u8]) -> Result<Log, tlog::Error> {
    tlog::parse(data, tlog::Dialect::bundled())
}

/// A table's values row by row, without the times (compared apart).
fn rows(log: &Log, msg: &str) -> Vec<String> {
    let t = &log.messages[msg];
    (0..t.len())
        .map(|r| {
            t.columns
                .iter()
                .map(|c| match c.resolved() {
                    logcore::Column::Str(v) => v[r].clone(),
                    logcore::Column::Array { data, width } => format!("{:?}", &data[r * width..(r + 1) * width]),
                    c => format!("{:?}", c.as_num().unwrap()[r]),
                })
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect()
}

#[test]
fn slice_keeps_range_and_context() {
    let data = &tlogs().into_iter().find(|(n, _)| n == "copter.tlog").unwrap().1;
    let full = parse(data).unwrap();
    let start = |name: &str| full.modes.iter().find(|m| m.name == name).unwrap().time;
    let (t0, t1) = (start("AUTO") + 1.0, start("RTL"));
    let (out, report) = tlog::slice(data, tlog::Dialect::bundled(), t0, t1).unwrap();
    assert!(report.in_range > 0 && report.context > 0 && report.dropped > 0, "{report:?}");
    let s = parse(&out).unwrap();

    // The frames in the range, all of them; a slice's time 0 is its start.
    for msg in ["ATTITUDE", "GLOBAL_POSITION_INT", "VFR_HUD", "SYS_STATUS"] {
        let ft = &full.messages[msg].time;
        let keep: Vec<usize> = (0..ft.len()).filter(|&i| ft[i] >= t0 && ft[i] <= t1).collect();
        assert!(!keep.is_empty(), "{msg}");
        let all = rows(&full, msg);
        let want: Vec<&String> = keep.iter().map(|&i| &all[i]).collect();
        let got = rows(&s, msg);
        assert_eq!(got.iter().collect::<Vec<_>>(), want, "{msg}");
        let st = &s.messages[msg].time;
        for (k, &i) in keep.iter().enumerate() {
            assert!((st[k] + t0 - ft[i]).abs() < 1e-6, "{msg} row {i}: {} in the slice, {} in the log", st[k], ft[i]);
        }
    }
    // Parameters at their values by the end.
    for p in full.params.values() {
        let v = p.history.iter().take_while(|(t, _)| *t <= t1).last().map(|&(_, v)| v);
        assert_eq!(s.params.get(&p.name).map(|q| q.value), v, "{}", p.name);
    }
    // Plans sent up to its end.
    for k in PlanKind::ALL {
        let want: Vec<_> = full.plans.get(k).iter().filter(|m| m.time <= t1).map(|m| &m.items).collect();
        let got: Vec<_> = s.plans.get(k).iter().map(|m| &m.items).collect();
        assert_eq!(got, want, "{k:?}");
    }
    // Mode and arming state at its start, firmware from the boot messages.
    assert_eq!(s.modes.first().map(|m| m.name.as_str()), Some("AUTO"));
    assert!(s.events.iter().any(|e| matches!(e.kind, logcore::EventKind::Arm)), "armed at the start: {:?}", s.events);
    assert_eq!((&s.firmware, s.vehicle), (&full.firmware, full.vehicle));
}

struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

/// Cut short: every table's rows are the original's first rows.
#[test]
fn cut_short_reads_as_far_as_it_goes() {
    for (name, data) in tlogs() {
        let full = parse(&data).unwrap();
        let mut rng = Lcg(5);
        for _ in 0..6 {
            let cut = data.len() / 10 + rng.next(data.len() * 9 / 10);
            let part = parse(&data[..cut]).unwrap_or_else(|e| panic!("{name} cut at {cut}: {e}"));
            for (msg, t) in &part.messages {
                let want = rows(&full, msg);
                let got = rows(&part, msg);
                assert!(got.len() <= want.len(), "{name} cut at {cut}: {msg} has more rows");
                assert!(got[..] == want[..got.len()], "{name} cut at {cut}: {msg} differs before the cut");
                assert_eq!(t.time[..], full.messages[msg].time[..t.len()], "{name} cut at {cut}: {msg} times");
            }
        }
    }
}

/// Garbled bytes and zeroed blocks: no panic.
#[test]
fn damaged_logs_read_without_panic() {
    for (name, data) in tlogs() {
        let mut rng = Lcg(3);
        for round in 0..8 {
            let mut d = data.clone();
            if round % 2 == 0 {
                for _ in 0..300 {
                    let i = rng.next(d.len());
                    d[i] = rng.next(256) as u8;
                }
            } else {
                let a = rng.next(d.len());
                let n = (2048 + rng.next(30000)).min(d.len() - a);
                d[a..a + n].fill(0);
            }
            if let Ok(log) = parse(&d) {
                for m in log.messages.keys() {
                    rows(&log, m);
                }
            }
            let _ = tlog::slice(&d, tlog::Dialect::bundled(), 1.0, 5.0);
            eprintln!("{name} round {round}: read");
        }
    }
}

/// A file's tables decoded when first read ([`tlog::parse_bytes`]) hold what the same
/// frames decoded as they arrive ([`tlog::parse`]) do, every value and every derived list
/// (modes, events, text, parameters, missions), in whole and damaged files alike.
#[test]
fn decoded_when_read_matches_decoded_on_arrival() {
    for (name, data) in tlogs() {
        let mut flipped = data.clone();
        for i in (100..flipped.len()).step_by(997) {
            flipped[i] ^= 0x5A;
        }
        for (what, bytes) in
            [("whole", data.clone()), ("cut short", data[..data.len() / 2].to_vec()), ("flipped", flipped)]
        {
            let eager = parse(&bytes).unwrap();
            let lazy = tlog::parse_bytes(std::sync::Arc::new(bytes), tlog::Dialect::bundled()).unwrap();
            assert!(
                lazy.messages.values().flat_map(|t| &t.columns).all(|c| matches!(c, logcore::Column::Lazy(_))),
                "{name} {what}: every column decoded when read"
            );
            // (maps whose order is the hasher's, compared by key)
            let sorted = |log: &Log| {
                let mut e: Vec<String> = log.enums.iter().map(|(k, v)| format!("{k:?}={v:?}")).collect();
                let mut d: Vec<String> = log.docs.iter().map(|(k, v)| format!("{k:?}={v:?}")).collect();
                e.sort();
                d.sort();
                (e, d)
            };
            assert!(sorted(&lazy) == sorted(&eager), "{name} {what}: enums and docs");
            let (mut lazy, mut eager) = (lazy, eager);
            for l in [&mut lazy, &mut eager] {
                l.enums.clear();
                l.docs.clear();
            }
            assert_eq!(format!("{lazy:?}"), format!("{eager:?}"), "{name} {what}");
        }
    }
}
