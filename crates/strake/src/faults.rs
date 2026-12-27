//! Faults the firmware recorded: a watchdog reset (`WDOG`), internal errors (`PM` and `MON`,
//! or `SYS_STATUS` in a telemetry log) and main loop stalls (`MON`).
//!
//! Decoded as ArduPilot's own tools do (WebTools Hardware Report, `decode_watchdog.py` and
//! `decode_ICSR.py` in `Tools/scripts`), with field names from every firmware version that
//! logged them. Pure analysis with no GUI dependency.

use logcore::{Log, MsgTable};

/// `AP_InternalError::error_t`, one name per bit (`AP_InternalError.h`).
pub const ERROR_NAMES: [&str; 30] = [
    "logger_mapfailure",
    "logger_missing_logstructure",
    "logger_logwrite_missingfmt",
    "logger_too_many_deletions",
    "logger_bad_getfilename",
    "panic",
    "logger_flushing_without_sem",
    "logger_bad_current_block",
    "logger_blockcount_mismatch",
    "logger_dequeue_failure",
    "constraining_nan",
    "watchdog_reset",
    "iomcu_reset",
    "iomcu_fail",
    "spi_fail",
    "main_loop_stuck",
    "gcs_bad_missionprotocol_link",
    "bitmask_range",
    "gcs_offset",
    "i2c_isr",
    "flow_of_control",
    "switch_full_sector_recursion",
    "bad_rotation",
    "stack_overflow",
    "imu_reset",
    "gpio_isr",
    "mem_guard",
    "dma_fail",
    "params_restored",
    "invalid_arg_or_result",
];

/// The errors set in an internal error mask, by name; a bit without one as `bit N`.
pub fn error_names(mask: u32) -> Vec<String> {
    (0..32)
        .filter(|b| mask & (1 << b) != 0)
        .map(|b| ERROR_NAMES.get(b).map_or_else(|| format!("bit {b}"), |n| n.to_string()))
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct Faults {
    /// Each distinct `WDOG` record: the state saved just before a watchdog reset.
    pub watchdogs: Vec<Watchdog>,
    /// Each change in the internal errors, in time order.
    pub errors: Vec<ErrorChange>,
    /// Each stretch of `MON` records: the main loop stuck for 200 ms or more.
    pub stalls: Vec<Stall>,
}

impl Faults {
    pub fn is_empty(&self) -> bool {
        self.watchdogs.is_empty() && self.errors.is_empty() && self.stalls.is_empty()
    }
}

/// One `WDOG` record. Fields an older firmware or SITL didn't log are `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct Watchdog {
    /// When this boot logged it, not when the reset happened.
    pub time: f64,
    pub task: Option<i64>,
    pub errors: Option<u32>,
    pub error_count: Option<u32>,
    pub error_line: Option<u32>,
    pub mav_msg: Option<u32>,
    pub mav_cmd: Option<u32>,
    pub sem_line: Option<u32>,
    pub fault_line: Option<u32>,
    pub fault_type: Option<u32>,
    pub fault_addr: Option<u32>,
    pub fault_prio: Option<u32>,
    pub icsr: Option<u32>,
    pub lr: Option<u32>,
    pub thread: Option<String>,
    /// The record as `decode_watchdog.py` takes it: `WDOG {TimeUS : 1, Tsk : -3, …}`.
    pub raw: String,
}

/// A change in the internal error mask, or in the line that raised the last error.
#[derive(Clone, Debug, PartialEq)]
pub struct ErrorChange {
    pub time: f64,
    /// Every error raised since boot.
    pub mask: u32,
    /// The errors first raised here.
    pub new: u32,
    /// Errors raised since the previous change, when the log counts them.
    pub count: Option<u32>,
    /// The source line that raised the last one, when the log has it.
    pub line: Option<u32>,
}

/// A stretch of `MON` records: one main loop stall.
#[derive(Clone, Debug, PartialEq)]
pub struct Stall {
    pub start: f64,
    pub end: f64,
    /// The longest loop delay logged, in ms.
    pub max_delay_ms: f64,
    /// What the loop was doing at the longest delay.
    pub task: Option<i64>,
    pub mav_msg: Option<u32>,
    pub mav_cmd: Option<u32>,
    pub sem_line: Option<u32>,
}

pub fn analyze(log: &Log) -> Faults {
    Faults { watchdogs: watchdogs(log), errors: internal_errors(log), stalls: stalls(log) }
}

/// The first of `names` the table has, as a column of whole numbers.
fn col(t: &MsgTable, names: &[&str]) -> Option<Vec<f64>> {
    names.iter().find_map(|n| t.num(n)).map(|c| c.into_owned())
}

fn at(c: &Option<Vec<f64>>, i: usize) -> Option<f64> {
    c.as_ref().and_then(|c| c.get(i).copied()).filter(|v| v.is_finite())
}

fn u(c: &Option<Vec<f64>>, i: usize) -> Option<u32> {
    at(c, i).map(|v| v as u32)
}

fn watchdogs(log: &Log) -> Vec<Watchdog> {
    let Some(t) = log.messages.get("WDOG") else { return Vec::new() };
    let c = |names: &[&str]| col(t, names);
    let (task, ie, iec, iel) = (c(&["Tsk", "Task"]), c(&["IE", "IErr"]), c(&["IEC", "IErrCnt"]), c(&["IEL", "IErrLn"]));
    let (mm, mc, sl) = (c(&["MvMsg", "MavMsg"]), c(&["MvCmd", "MavCmd"]), c(&["SmLn", "SemLine"]));
    let (fl, ft, fa, fp, icsr, lr) = (c(&["FL"]), c(&["FT"]), c(&["FA"]), c(&["FP"]), c(&["ICSR"]), c(&["LR"]));
    let tn = t.str("TN");
    let mut out: Vec<Watchdog> = Vec::new();
    for (i, &time) in t.time.iter().enumerate() {
        let mut parts = vec![format!("TimeUS : {}", (time * 1e6).round() as i64)];
        for f in t.fields.iter().filter(|f| f.name != "TimeUS") {
            let v = match t.str(&f.name) {
                Some(s) => s.get(i).map(|s| s.trim_end_matches('\0').to_string()).unwrap_or_default(),
                None => t.num_at(&f.name, i).map(|v| format!("{}", v as i64)).unwrap_or_default(),
            };
            parts.push(format!("{} : {v}", f.name));
        }
        let w = Watchdog {
            time,
            task: at(&task, i).map(|v| v as i64),
            errors: u(&ie, i),
            error_count: u(&iec, i),
            error_line: u(&iel, i),
            mav_msg: u(&mm, i),
            mav_cmd: u(&mc, i),
            sem_line: u(&sl, i),
            fault_line: u(&fl, i),
            fault_type: u(&ft, i),
            fault_addr: u(&fa, i),
            fault_prio: u(&fp, i),
            icsr: u(&icsr, i),
            lr: u(&lr, i),
            thread: tn.and_then(|s| s.get(i)).map(|s| s.trim_end_matches('\0').to_string()),
            raw: format!("WDOG {{{}}}", parts.join(", ")),
        };
        // The firmware logs the same record once a second for the whole boot.
        let key = |a: &Watchdog| Watchdog { time: 0.0, raw: String::new(), ..a.clone() };
        if !out.iter().any(|o| key(o) == key(&w)) {
            out.push(w);
        }
    }
    out
}

/// Internal errors over time from `PM` and `MON` (DataFlash) or `SYS_STATUS` (MAVLink),
/// merged as WebTools does: a row when the mask or the line changes, with the count of
/// errors since the row before.
fn internal_errors(log: &Log) -> Vec<ErrorChange> {
    // (time, mask, count since boot, line)
    let mut rows: Vec<(f64, u32, Option<u32>, Option<u32>)> = Vec::new();
    let mut add = |t: &MsgTable, mask: Option<Vec<f64>>, count: Option<Vec<f64>>, line: Option<Vec<f64>>| {
        if mask.is_none() {
            return;
        }
        for (i, &time) in t.time.iter().enumerate() {
            if let Some(m) = u(&mask, i) {
                rows.push((time, m, u(&count, i), u(&line, i)));
            }
        }
    };
    if let Some(t) = log.messages.get("PM") {
        add(t, col(t, &["InE", "IntE", "IntErr"]), col(t, &["ErC", "ErrC", "IntEC", "IntErrCnt"]), col(t, &["ErrL"]));
    }
    if let Some(t) = log.messages.get("MON") {
        add(t, col(t, &["IErr"]), col(t, &["IErrCnt"]), col(t, &["IErrLn"]));
    }
    if let Some(t) = log.messages.get("SYS_STATUS") {
        // `errors_count1` and `2` hold the mask's low and high halves, `errors_count4` the
        // count's low 16 bits (`GCS_MAVLINK::send_sys_status`).
        if let (Some(lo), Some(hi)) = (t.num("errors_count1"), t.num("errors_count2")) {
            let mask: Vec<f64> =
                lo.iter().zip(hi.iter()).map(|(l, h)| ((*h as u32) << 16 | *l as u32) as f64).collect();
            add(t, Some(mask), col(t, &["errors_count4"]), None);
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut out: Vec<ErrorChange> = Vec::new();
    // Last row's mask and count since boot.
    let (mut mask, mut total, mut line) = (0u32, None::<u32>, None::<u32>);
    for (time, m, count, l) in rows {
        if m == mask && (l == line || l.is_none()) {
            // Same errors: only the count may have grown.
            if let (Some(last), Some(c), Some(prev)) = (out.last_mut(), count, total) {
                if c > prev {
                    last.count = Some(last.count.unwrap_or(0) + c - prev);
                }
            }
        } else if m != 0 {
            out.push(ErrorChange {
                time,
                mask: m,
                new: m & !mask,
                count: count.map(|c| c.saturating_sub(total.unwrap_or(0))),
                line: l.filter(|&l| l > 0),
            });
        }
        mask = m;
        line = l.or(line);
        if count.is_some() {
            total = count;
        }
    }
    out
}

fn stalls(log: &Log) -> Vec<Stall> {
    let Some(t) = log.messages.get("MON") else { return Vec::new() };
    let c = |names: &[&str]| col(t, names);
    let (dly, task) = (c(&["Dly", "LDelay"]), c(&["Tsk", "Task"]));
    let (mm, mc, sl) = (c(&["MM", "MavMsg"]), c(&["MC", "MavCmd"]), c(&["SmLn", "SemLine"]));
    let mut out: Vec<Stall> = Vec::new();
    for (i, &time) in t.time.iter().enumerate() {
        let d = at(&dly, i).unwrap_or(0.0);
        let row = Stall {
            start: time,
            end: time,
            max_delay_ms: d,
            task: at(&task, i).map(|v| v as i64),
            mav_msg: u(&mm, i),
            mav_cmd: u(&mc, i),
            sem_line: u(&sl, i),
        };
        // The monitor logs every 100 ms while the loop is stuck, so a gap of more than
        // half a second starts another stall.
        match out.last_mut() {
            Some(s) if time - s.end <= 0.5 => {
                s.end = time;
                if d > s.max_delay_ms {
                    *s = Stall { start: s.start, ..row };
                }
            }
            _ => out.push(row),
        }
    }
    out
}

/// A scheduler task number, with its meaning when it is one of the special values.
pub fn task_text(task: i64) -> String {
    match task {
        -1 => "-1 (pre-loop)".into(),
        -2 => "-2 (fast loop)".into(),
        -3 => "-3 (waiting for sample)".into(),
        n => n.to_string(),
    }
}

/// A MAVLink message id with its name, from the bundled definitions.
pub fn mav_msg_text(id: u32) -> String {
    if id == 0 {
        return "0 (none)".into();
    }
    match tlog::Dialect::bundled().message_name(id) {
        Some(n) => format!("{id} ({n})"),
        None => id.to_string(),
    }
}

/// A MAV_CMD number with its name, from the bundled definitions.
pub fn mav_cmd_text(cmd: u32) -> String {
    if cmd == 0 {
        return "0 (none)".into();
    }
    match tlog::Dialect::bundled().enum_table("MAV_CMD").and_then(|e| e.label(cmd as f64)) {
        Some(n) => format!("{cmd} ({n})"),
        None => cmd.to_string(),
    }
}

/// `FT`: the fault handler that saved the state (`AP_HAL_ChibiOS/system.cpp`).
pub fn fault_type_text(ft: u32) -> String {
    let name = match ft {
        0 => "none",
        1 => "Reset",
        2 => "NMI",
        3 => "HardFault",
        4 => "MemManage",
        5 => "BusFault",
        6 => "UsageFault",
        _ => return ft.to_string(),
    };
    format!("{ft} ({name})")
}

fn exception_name(v: u32) -> String {
    match v {
        0 => "Thread mode".into(),
        1 | 7..=10 | 13 => "Reserved".into(),
        2 => "NMI".into(),
        3 => "Hard fault".into(),
        4 => "Memory management fault".into(),
        5 => "Bus fault".into(),
        6 => "Usage fault".into(),
        11 => "SVCall".into(),
        12 => "Reserved for Debug".into(),
        14 => "PendSV".into(),
        15 => "SysTick".into(),
        n => format!("IRQ{}", n - 16),
    }
}

/// The Cortex-M4/M7 Interrupt Control and State Register, field by field, as
/// `decode_ICSR.py` prints it (reserved fields left out). VECTPENDING is bits 12–20, as
/// ARMv7-M defines it, where the script reads 12–18 (an M4's, whose bits 19–20 read as 0):
/// an H7's exception numbers run past 127.
pub fn decode_icsr(icsr: u32) -> Vec<String> {
    let bits = |lo: u32, hi: u32| (icsr >> lo) & ((1u32 << (hi - lo + 1)) - 1);
    let flag = |v: u32, on: &str, off: &str| if v != 0 { on.to_string() } else { off.to_string() };
    let fields = [
        ("VECTACTIVE", bits(0, 8), exception_name(bits(0, 8))),
        (
            "RETOBASE",
            bits(11, 11),
            flag(bits(11, 11), "no (or no more) active exceptions", "preempted active exceptions"),
        ),
        ("VECTPENDING", bits(12, 20), exception_name(bits(12, 20))),
        ("ISRPENDING", bits(22, 22), flag(bits(22, 22), "Interrupt pending", "No pending interrupt")),
        ("PENDSTSET", bits(26, 26), flag(bits(26, 26), "SysTick pending", "SysTick not pending")),
        ("PENDSVSET", bits(28, 28), flag(bits(28, 28), "PendSV pending", "PendSV not pending")),
        ("NMIPENDSET", bits(31, 31), flag(bits(31, 31), "NMI pending", "NMI not pending")),
    ];
    fields.iter().map(|(n, v, d)| format!("{n}: {v} ({d})")).collect()
}

impl Watchdog {
    /// Label and value of each field the record has, for display and for copying.
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let mut r = Vec::new();
        let hex = |v: u32| format!("0x{v:08X}");
        if let Some(v) = self.task {
            r.push(("Scheduler task", task_text(v)));
        }
        if let Some(v) = self.errors {
            let names = error_names(v);
            let names = if names.is_empty() { "none".to_string() } else { names.join(", ") };
            r.push(("Internal errors", format!("0x{v:X} ({names})")));
        }
        if let Some(v) = self.error_count {
            r.push(("Internal error count", v.to_string()));
        }
        if let Some(v) = self.error_line {
            r.push(("Internal error line", v.to_string()));
        }
        if let Some(v) = self.mav_msg {
            r.push(("Last MAVLink message", mav_msg_text(v)));
        }
        if let Some(v) = self.mav_cmd {
            r.push(("Last MAVLink command", mav_cmd_text(v)));
        }
        if let Some(v) = self.sem_line {
            r.push(("Semaphore line", if v == 0 { "0 (not waiting)".into() } else { v.to_string() }));
        }
        if let Some(v) = self.fault_type {
            r.push(("Fault type", fault_type_text(v)));
        }
        // Without a fault, its fields are all zero: the record keeps them, the rows don't.
        if self.fault_type == Some(0) {
            return r;
        }
        if let Some(v) = self.fault_line {
            r.push(("Fault line", v.to_string()));
        }
        if let Some(v) = self.fault_addr {
            r.push(("Fault address", hex(v)));
        }
        if let Some(v) = self.fault_prio {
            r.push(("Fault thread priority", v.to_string()));
        }
        if let Some(v) = self.icsr {
            r.push(("Fault ICSR", hex(v)));
        }
        if let Some(v) = self.lr {
            r.push(("Fault link register", hex(v)));
        }
        if let Some(v) = &self.thread {
            r.push(("Fault thread", if v.is_empty() { "—".into() } else { v.clone() }));
        }
        r
    }

    /// Plain text of the record for a bug report: the decoded fields, the ICSR's, and the
    /// record as `decode_watchdog.py` takes it.
    pub fn text(&self) -> String {
        let mut s = String::from("Watchdog reset\n");
        for (k, v) in self.rows() {
            s.push_str(&format!("{k}: {v}\n"));
            if k == "Fault ICSR" {
                for line in decode_icsr(self.icsr.unwrap_or(0)) {
                    s.push_str(&format!("    {line}\n"));
                }
            }
        }
        s.push_str(&self.raw);
        s.push('\n');
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta};

    fn table(name: &str, fields: &[(&str, Vec<f64>)], time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: fields
                .iter()
                .map(|(n, _)| FieldMeta { name: (*n).into(), unit: None, mult: None, kind: 'I' })
                .collect(),
            columns: fields.iter().map(|(_, v)| Column::Num(v.clone())).collect(),
            time,
        }
    }

    #[test]
    fn names_match_the_log_metadata() {
        let enums = crate::discrete::parse_logmessages(include_str!("../data/log_enums.xml"));
        let t = &enums[&("PM".to_string(), "InE".to_string())];
        assert!(t.bitmask);
        for (bit, name) in ERROR_NAMES.iter().enumerate() {
            assert_eq!(t.entry((1u64 << bit) as f64).map(|e| e.name.as_str()), Some(*name), "bit {bit}");
        }
        assert_eq!(error_names(0x2000800), ["watchdog_reset", "gpio_isr"]);
        assert_eq!(error_names(1 << 31), ["bit 31"]);
    }

    #[test]
    fn watchdog_records_are_decoded_once() {
        // As a CubeOrangePlus logged it after a watchdog reset: the same record every second.
        let n = 3;
        let mut t = table(
            "WDOG",
            &[
                ("Tsk", vec![-3.0; n]),
                ("IE", vec![33558528.0; n]),
                ("IEC", vec![2.0; n]),
                ("IEL", vec![633.0; n]),
                ("MvMsg", vec![76.0; n]),
                ("MvCmd", vec![400.0; n]),
                ("SmLn", vec![0.0; n]),
                ("FL", vec![122.0; n]),
                ("FT", vec![3.0; n]),
                ("FA", vec![0.0; n]),
                ("FP", vec![181.0; n]),
                ("ICSR", vec![4196355.0; n]),
                ("LR", vec![135203219.0; n]),
            ],
            vec![3.4, 4.5, 5.6],
        );
        t.fields.push(FieldMeta { name: "TN".into(), unit: None, mult: None, kind: 'n' });
        t.columns.push(Column::Str(vec!["SPI1".into(); n]));
        let mut log = Log::new(logcore::LogFormat::DataFlashBin);
        log.messages.insert("WDOG".into(), t);
        let f = analyze(&log);
        assert_eq!(f.watchdogs.len(), 1);
        let w = &f.watchdogs[0];
        assert_eq!(w.time, 3.4);
        let rows = w.rows();
        let get = |k: &str| rows.iter().find(|(l, _)| *l == k).map(|(_, v)| v.as_str()).unwrap();
        assert_eq!(get("Scheduler task"), "-3 (waiting for sample)");
        assert_eq!(get("Internal errors"), "0x2001000 (iomcu_reset, gpio_isr)");
        assert_eq!(get("Last MAVLink message"), "76 (COMMAND_LONG)");
        assert_eq!(get("Last MAVLink command"), "400 (COMPONENT_ARM_DISARM)");
        assert_eq!(get("Semaphore line"), "0 (not waiting)");
        assert_eq!(get("Fault type"), "3 (HardFault)");
        assert_eq!(get("Fault ICSR"), "0x00400803");
        assert_eq!(get("Fault thread"), "SPI1");
        // decode_ICSR.py on 4196355: VECTACTIVE 3, RETOBASE 1, ISRPENDING 1.
        let icsr = decode_icsr(4196355);
        assert_eq!(icsr[0], "VECTACTIVE: 3 (Hard fault)");
        assert_eq!(icsr[1], "RETOBASE: 1 (no (or no more) active exceptions)");
        assert_eq!(icsr[3], "ISRPENDING: 1 (Interrupt pending)");
        // An H7's interrupt 128 pending: exception 144, past an M4's 7 bits.
        assert!(decode_icsr(144 << 12)[2].starts_with("VECTPENDING: 144 "), "{:?}", decode_icsr(144 << 12));
        assert!(w.raw.starts_with("WDOG {TimeUS : 3400000, Tsk : -3, IE : 33558528,"), "{}", w.raw);
        assert!(w.raw.ends_with("LR : 135203219, TN : SPI1}"), "{}", w.raw);
        assert!(w.text().contains("    VECTACTIVE: 3 (Hard fault)\n"));

        // A reset without a fault: no fault rows, but the record keeps every field.
        let plain = Watchdog { fault_type: Some(0), ..w.clone() };
        assert_eq!(plain.rows().last().map(|(l, _)| *l), Some("Fault type"));
        assert!(plain.text().contains("ICSR : 4196355"));
    }

    #[test]
    fn sitl_watchdog_has_fewer_fields() {
        let t = table(
            "WDOG",
            &[("Task", vec![-2.0]), ("IErr", vec![0.0]), ("IErrCnt", vec![0.0]), ("MavCmd", vec![0.0])],
            vec![1.0],
        );
        let mut log = Log::new(logcore::LogFormat::DataFlashBin);
        log.messages.insert("WDOG".into(), t);
        let rows = analyze(&log).watchdogs[0].rows();
        let labels: Vec<_> = rows.iter().map(|(l, _)| *l).collect();
        assert_eq!(labels, ["Scheduler task", "Internal errors", "Internal error count", "Last MAVLink command"]);
        assert_eq!(rows[1].1, "0x0 (none)");
        assert_eq!(rows[3].1, "0 (none)");
    }

    #[test]
    fn internal_errors_merge_pm_and_mon_into_changes() {
        let mut log = Log::new(logcore::LogFormat::DataFlashBin);
        let pm = table(
            "PM",
            &[
                ("InE", vec![0.0, 2048.0, 2048.0, 3072.0, 3072.0]),
                ("ErC", vec![0.0, 1.0, 2.0, 4.0, 6.0]),
                ("ErrL", vec![0.0, 310.0, 77.0, 120.0, 120.0]),
            ],
            vec![1.0, 2.0, 3.0, 4.0, 5.0],
        );
        log.messages.insert("PM".into(), pm);
        // MON between PM rows: the same mask raised again at another line, which PM then logs too.
        let mon = table(
            "MON",
            &[("IErr", vec![2048.0]), ("IErrCnt", vec![2.0]), ("IErrLn", vec![77.0]), ("Dly", vec![250.0])],
            vec![2.5],
        );
        log.messages.insert("MON".into(), mon);
        let e = analyze(&log).errors;
        let brief: Vec<_> = e.iter().map(|c| (c.time, c.new, c.count, c.line)).collect();
        assert_eq!(
            brief,
            [
                (2.0, 2048, Some(1), Some(310)),
                (2.5, 0, Some(1), Some(77)),
                // 4 since boot at 4 s, 6 at 5 s: the count at the same mask and line adds up.
                (4.0, 1024, Some(4), Some(120)),
            ]
        );
    }

    #[test]
    fn older_pm_names_and_tlog_sys_status() {
        let mut log = Log::new(logcore::LogFormat::DataFlashBin);
        log.messages.insert(
            "PM".into(),
            table("PM", &[("IntErr", vec![0.0, 32.0]), ("IntErrCnt", vec![0.0, 1.0])], vec![1.0, 2.0]),
        );
        assert_eq!(analyze(&log).errors[0].new, 32);

        let mut log = Log::new(logcore::LogFormat::DataFlashBin);
        log.messages.insert(
            "SYS_STATUS".into(),
            table(
                "SYS_STATUS",
                &[
                    ("errors_count1", vec![0.0, 0.0, 2048.0]),
                    ("errors_count2", vec![0.0, 512.0, 512.0]),
                    ("errors_count4", vec![0.0, 1.0, 3.0]),
                ],
                vec![1.0, 2.0, 3.0],
            ),
        );
        let e = analyze(&log).errors;
        assert_eq!(e.len(), 2);
        assert_eq!((e[0].new, e[0].count, e[0].line), (1 << 25, Some(1), None));
        assert_eq!(error_names(e[1].new), ["watchdog_reset"]);
        assert_eq!(e[1].count, Some(2));
    }

    #[test]
    fn mon_records_group_into_stalls() {
        let mut log = Log::new(logcore::LogFormat::DataFlashBin);
        let mon = table(
            "MON",
            &[
                ("Dly", vec![200.0, 300.0, 400.0, 210.0]),
                ("Tsk", vec![5.0, 5.0, 7.0, -2.0]),
                ("MM", vec![0.0, 0.0, 76.0, 0.0]),
                ("SmLn", vec![0.0, 0.0, 512.0, 0.0]),
            ],
            vec![10.0, 10.1, 10.2, 30.0],
        );
        log.messages.insert("MON".into(), mon);
        let s = analyze(&log).stalls;
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].start, s[0].end, s[0].max_delay_ms, s[0].task), (10.0, 10.2, 400.0, Some(7)));
        assert_eq!((s[0].mav_msg, s[0].sem_line), (Some(76), Some(512)));
        assert_eq!((s[1].start, s[1].task), (30.0, Some(-2)));
    }
}
