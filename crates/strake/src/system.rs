//! System performance and memory: main loop timing, CPU load and free memory (`PM`, or
//! `SYS_STATUS` and `MEMINFO` in a `.tlog`), and how much of each thread's stack was used
//! (`STAK`). WebTools' Hardware Report plots the same records.
//!
//! Pure analysis with no GUI dependency, cached with the rest of [`crate::diagnostics`].

use logcore::Log;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct System {
    /// Main loop rate (`PM.LR`), Hz: the average, the lowest, and when it was lowest.
    pub loop_rate: Option<(f64, f64, f64)>,
    /// The longest single loop (`PM.MaxT`), in microseconds, and when it was logged.
    pub slowest_loop: Option<(f64, f64)>,
    /// Long loops (`PM.NLon`) out of all loops measured (`PM.NL`).
    pub long_loops: Option<(u64, u64)>,
    /// CPU load in percent.
    pub load: Option<Peak>,
    /// Free memory in bytes, at its lowest.
    pub free_memory: Option<Low>,
    /// Each thread's stack use, highest priority first.
    pub stacks: Vec<StackUse>,
}

impl System {
    pub fn is_empty(&self) -> bool {
        *self == System::default()
    }
}

/// The average and the highest of a series, and when the highest was first reached.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak {
    pub mean: f64,
    pub max: f64,
    pub at: f64,
}

/// The first and the lowest of a series, and when the lowest was first reached.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Low {
    pub first: f64,
    pub min: f64,
    pub at: f64,
}

/// One thread's stack, as `STAK` logs it (ChibiOS boards, one thread every 0.1 s in turn).
#[derive(Clone, Debug, PartialEq)]
pub struct StackUse {
    /// The table its rows are in, e.g. `STAK[3]` (instance: the thread's place in the list).
    pub table: String,
    pub name: String,
    pub priority: u32,
    /// Stack size in bytes.
    pub total: u32,
    /// The least free stack seen, in bytes, and when.
    pub least_free: u32,
    pub at: f64,
}

impl StackUse {
    /// The most stack used, in percent.
    pub fn most_used_pct(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        100.0 * f64::from(self.total.saturating_sub(self.least_free)) / f64::from(self.total)
    }
}

pub fn analyze(log: &Log) -> System {
    let mut s = System { stacks: stacks(log), ..System::default() };
    if let Some(pm) = log.messages.get("PM") {
        let time = &pm.time;
        let col = |names: &[&str]| names.iter().find_map(|n| pm.num(n));
        if let Some(lr) = col(&["LR"]) {
            // (0 or less: not measured)
            let v: Vec<f64> = lr.iter().map(|&x| if x > 0.0 { x } else { f64::NAN }).collect();
            if let Some(l) = low(time, &v) {
                let n = v.iter().filter(|x| x.is_finite()).count();
                let mean = v.iter().filter(|x| x.is_finite()).sum::<f64>() / n as f64;
                s.loop_rate = Some((mean, l.min, l.at));
            }
        }
        if let Some(maxt) = col(&["MaxT"]) {
            s.slowest_loop = peak(time, &maxt, 1.0).map(|p| (p.max, p.at));
        }
        if let (Some(nlon), Some(nl)) = (col(&["NLon"]), col(&["NL", "NLoop"])) {
            let sum = |c: &[f64]| c.iter().filter(|x| x.is_finite() && **x >= 0.0).sum::<f64>() as u64;
            let all = sum(&nl);
            if all > 0 {
                s.long_loops = Some((sum(&nlon), all));
            }
        }
        // Logged in tenths of a percent (`load_average() * 1000`).
        s.load = col(&["Load"]).and_then(|c| peak(time, &c, 0.1));
        s.free_memory = col(&["Mem"]).and_then(|c| low(time, &c));
    } else {
        // A .tlog: SYS_STATUS.load is in tenths of a percent too; MEMINFO.freemem stops at
        // 65535, so freemem32 is read when the sender filled it in.
        if let Some(t) = log.messages.get("SYS_STATUS") {
            s.load = t.num("load").and_then(|c| peak(&t.time, &c, 0.1));
        }
        if let Some(t) = log.messages.get("MEMINFO") {
            // (row by row: freemem32 where it was filled in, else freemem)
            let mem = match (t.num("freemem32"), t.num("freemem")) {
                (Some(m32), Some(m)) => {
                    Some(m32.iter().zip(m.iter()).map(|(&a, &b)| if a > 0.0 { a } else { b }).collect())
                }
                (m32, m) => m32.or(m).map(|c| c.to_vec()),
            };
            s.free_memory = mem.and_then(|c: Vec<f64>| low(&t.time, &c));
        }
    }
    s
}

fn peak(time: &[f64], v: &[f64], scale: f64) -> Option<Peak> {
    let (mut sum, mut n, mut max, mut at) = (0.0, 0usize, f64::NEG_INFINITY, 0.0);
    for (&t, &x) in time.iter().zip(v) {
        if !x.is_finite() {
            continue;
        }
        sum += x;
        n += 1;
        if x > max {
            max = x;
            at = t;
        }
    }
    (n > 0).then_some(Peak { mean: sum / n as f64 * scale, max: max * scale, at })
}

fn low(time: &[f64], v: &[f64]) -> Option<Low> {
    let mut out: Option<Low> = None;
    for (&t, &x) in time.iter().zip(v) {
        if !x.is_finite() {
            continue;
        }
        match &mut out {
            None => out = Some(Low { first: x, min: x, at: t }),
            Some(l) if x < l.min => {
                l.min = x;
                l.at = t;
            }
            Some(_) => {}
        }
    }
    out
}

/// Each `STAK` instance's stack use. Rows with no stack size, or more free than the size,
/// are damaged records and are left out. A thread's name is the one most of its rows give.
fn stacks(log: &Log) -> Vec<StackUse> {
    let mut out = Vec::new();
    for t in log.messages.values().filter(|t| t.base == "STAK") {
        let (Some(pri), Some(total), Some(free), Some(names)) =
            (t.num("Pri"), t.num("Total"), t.num("Free"), t.str("Name"))
        else {
            continue;
        };
        let mut best: Option<StackUse> = None;
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for i in 0..t.len() {
            let (Some(&p), Some(&tot), Some(&f)) = (pri.get(i), total.get(i), free.get(i)) else { break };
            if !(tot.is_finite() && f.is_finite()) || tot <= 0.0 || f < 0.0 || f > tot {
                continue;
            }
            let name = names.get(i).map_or("", |n| n.trim_end_matches('\0').trim());
            match counts.iter_mut().find(|(n, _)| *n == name) {
                Some((_, c)) => *c += 1,
                None => counts.push((name, 1)),
            }
            if best.as_ref().is_none_or(|b| f < f64::from(b.least_free)) {
                best = Some(StackUse {
                    table: t.name.clone(),
                    name: String::new(),
                    priority: p as u32,
                    total: tot as u32,
                    least_free: f as u32,
                    at: t.time[i],
                });
            }
        }
        if let Some(mut b) = best {
            // (the first name to reach the highest count)
            let top = counts.iter().map(|(_, c)| *c).max().unwrap_or(0);
            b.name = counts.iter().find(|(_, c)| *c == top).map_or(String::new(), |(n, _)| (*n).to_string());
            out.push(b);
        }
    }
    // Highest priority first, as WebTools lists them; then in the order the board lists them.
    out.sort_by(|a, b| {
        b.priority.cmp(&a.priority).then_with(|| {
            let inst = |s: &StackUse| log.messages.get(&s.table).and_then(|t| t.instance).unwrap_or(i64::MAX);
            inst(a).cmp(&inst(b))
        })
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta, LogFormat, MsgTable};

    fn table(name: &str, instance: Option<i64>, fields: Vec<(&str, Column)>, time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.split('[').next().unwrap_or(name).into(),
            instance,
            fields: fields
                .iter()
                .map(|(n, c)| FieldMeta {
                    name: (*n).into(),
                    unit: None,
                    mult: None,
                    kind: if matches!(c, Column::Str(_)) { 'N' } else { 'H' },
                })
                .collect(),
            columns: fields.into_iter().map(|(_, c)| c).collect(),
            time,
        }
    }

    fn num(v: &[f64]) -> Column {
        Column::Num(v.to_vec())
    }

    fn stak(id: i64, pri: f64, total: f64, free: &[f64], names: &[&str]) -> MsgTable {
        let n = free.len();
        table(
            &format!("STAK[{id}]"),
            Some(id),
            vec![
                ("Id", num(&vec![id as f64; n])),
                ("Pri", num(&vec![pri; n])),
                ("Total", num(&vec![total; n])),
                ("Free", num(free)),
                ("Name", Column::Str(names.iter().map(|s| s.to_string()).collect())),
            ],
            (0..n).map(|i| 10.0 + i as f64).collect(),
        )
    }

    fn add(log: &mut Log, t: MsgTable) {
        log.messages.insert(t.name.clone(), t);
    }

    #[test]
    fn pm_gives_loop_load_and_memory() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        add(
            &mut log,
            table(
                "PM",
                None,
                vec![
                    ("LR", num(&[399.0, 400.0, 380.0])),
                    ("NLon", num(&[6.0, 0.0, 2.0])),
                    ("NL", num(&[4000.0, 4000.0, 4000.0])),
                    ("MaxT", num(&[4998.0, 2600.0, 3332.0])),
                    ("Mem", num(&[214760.0, 209000.0, 209000.0])),
                    ("Load", num(&[112.0, 105.0, 104.0])),
                ],
                vec![1.0, 2.0, 3.0],
            ),
        );
        let s = analyze(&log);
        let (mean, lowest, at) = s.loop_rate.unwrap();
        assert!((mean - 393.0).abs() < 1e-9 && lowest == 380.0 && at == 3.0);
        assert_eq!(s.slowest_loop, Some((4998.0, 1.0)));
        assert_eq!(s.long_loops, Some((8, 12000)));
        let load = s.load.unwrap();
        assert!((load.max - 11.2).abs() < 1e-9 && load.at == 1.0);
        assert!((load.mean - 10.7).abs() < 1e-9);
        assert_eq!(s.free_memory, Some(Low { first: 214760.0, min: 209000.0, at: 2.0 }));
    }

    #[test]
    fn older_pm_names_its_loop_count_nloop() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        add(
            &mut log,
            table(
                "PM",
                None,
                vec![("NLon", num(&[1.0])), ("NLoop", num(&[4000.0])), ("MaxT", num(&[4998.0]))],
                vec![1.0],
            ),
        );
        let s = analyze(&log);
        assert_eq!(s.long_loops, Some((1, 4000)));
        assert_eq!((s.loop_rate, s.load, s.free_memory), (None, None, None));
    }

    #[test]
    fn tlog_reads_sys_status_and_meminfo() {
        let mut log = Log::new(LogFormat::Tlog);
        add(&mut log, table("SYS_STATUS", None, vec![("load", num(&[200.0, 250.0]))], vec![1.0, 2.0]));
        add(
            &mut log,
            table(
                "MEMINFO",
                None,
                vec![("freemem", num(&[65535.0, 65535.0])), ("freemem32", num(&[524288.0, 500000.0]))],
                vec![1.0, 2.0],
            ),
        );
        let s = analyze(&log);
        assert_eq!(s.load, Some(Peak { mean: 22.5, max: 25.0, at: 2.0 }));
        assert_eq!(s.free_memory, Some(Low { first: 524288.0, min: 500000.0, at: 2.0 }));
        // A sender without freemem32 (zero): freemem.
        log.messages.get_mut("MEMINFO").unwrap().columns[1] = num(&[0.0, 0.0]);
        assert_eq!(analyze(&log).free_memory.map(|l| l.min), Some(65535.0));
        // One row without it, among rows with it: that row's freemem, not 0 bytes.
        log.messages.get_mut("MEMINFO").unwrap().columns[1] = num(&[0.0, 500000.0]);
        assert_eq!(analyze(&log).free_memory.map(|l| l.min), Some(65535.0));
        log.messages.get_mut("MEMINFO").unwrap().columns[0] = num(&[600000.0, 65535.0]);
        log.messages.get_mut("MEMINFO").unwrap().columns[1] = num(&[0.0, 500000.0]);
        assert_eq!(analyze(&log).free_memory.map(|l| l.min), Some(500000.0));
    }

    #[test]
    fn stacks_by_priority_without_damaged_rows() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        // A damaged record, as a real log holds one: every field zero.
        let mut main = stak(0, 182.0, 7168.0, &[5836.0, 4256.0, 0.0], &["ArduCopter", "ArduCopter", ""]);
        main.columns[2] = num(&[7168.0, 7168.0, 0.0]);
        add(&mut log, main);
        add(&mut log, stak(1, 1.0, 496.0, &[288.0, 300.0], &["idle", "idle"]));
        add(&mut log, stak(20, 176.0, 1456.0, &[976.0, 900.0, 980.0], &["I2C0", "I2", "I2C0"]));
        add(&mut log, stak(255, 255.0, 1536.0, &[1016.0], &["ISR"]));
        // Free above the size: damaged.
        add(&mut log, stak(21, 176.0, 1456.0, &[2000.0, 1000.0], &["I2C1", "I2C1"]));
        let s = analyze(&log).stacks;
        let order: Vec<&str> = s.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(order, ["ISR", "ArduCopter", "I2C0", "I2C1", "idle"]);
        let main = &s[1];
        assert_eq!((main.table.as_str(), main.least_free, main.at), ("STAK[0]", 4256, 11.0));
        assert!((main.most_used_pct() - 100.0 * (7168.0 - 4256.0) / 7168.0).abs() < 1e-9);
        assert_eq!((s[2].least_free, s[2].at), (900, 11.0), "a damaged name still counts its free stack");
        assert_eq!(s[3].least_free, 1000);
    }
}
