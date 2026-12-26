//! A time slice of a binary log: the records in a time range, plus what a reader needs to
//! make sense of them, so a smaller file can be shared for one incident.

use crate::{decode_num, scan, Error, Fmt};

/// Message formats and units, firmware version: kept from anywhere in the log.
const ALWAYS: &[&str] = &["FMT", "FMTU", "UNIT", "MULT", "VER"];
/// Mission, fence and rally items: kept from before the range too, so the plans in effect
/// in it can be rebuilt.
/// Parameters too: those in effect in the range (later changes are left out).
const PLANS: &[&str] = &["CMD", "MISE", "FNCE", "RALY", "PARM"];
/// State at the start of the range: the last of each before it (per origin type for ORGN).
const STATE: &[&str] = &["MODE", "ARM", "ORGN"];
/// The boot banner: the log's first text messages (firmware, board, frame), which older
/// logs without VER are identified by.
const BOOT_TEXT: usize = 20;

/// What [`slice()`] kept.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SliceReport {
    /// Records in the time range.
    pub in_range: usize,
    /// Records from outside it kept for context (formats, parameters, plans, state).
    pub context: usize,
    pub dropped: usize,
}

/// The records of a binary log timed in `t0..=t1` (seconds, the log's own time) and the
/// context listed above, in their original order.
pub fn slice(data: &[u8], t0: f64, t1: f64) -> Result<(Vec<u8>, SliceReport), Error> {
    let mut out = Vec::new();
    let rep = slice_to(data, t0, t1, &mut out)?;
    Ok((out, rep))
}

/// [`slice()`], written to `out` as it goes: a long range of a large log isn't held in
/// memory.
pub fn slice_to(data: &[u8], t0: f64, t1: f64, out: &mut impl std::io::Write) -> Result<SliceReport, Error> {
    if !(t0.is_finite() && t1.is_finite() && t0 <= t1) {
        return Err(Error::Format("the time range must be two numbers, start before end".into()));
    }
    let sc = scan(data);
    if sc.records.is_empty() {
        return Err(Error::Format("no DataFlash records found".into()));
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Always,
        Plan,
        State,
        Text,
        Other,
    }
    let kinds: Vec<Kind> = (0..256)
        .map(|id| match &sc.fmts[id] {
            Some(f) if ALWAYS.contains(&f.name.as_str()) => Kind::Always,
            Some(f) if PLANS.contains(&f.name.as_str()) => Kind::Plan,
            Some(f) if STATE.contains(&f.name.as_str()) => Kind::State,
            Some(f) if f.name == "MSG" => Kind::Text,
            _ => Kind::Other,
        })
        .collect();
    let mut keep = vec![false; sc.records.len()];
    let mut rep = SliceReport::default();
    // The latest state record before the range, by (message id, origin type): latest in
    // time, as records can be out of file order after a clock step (ties: later in file).
    let mut last_state: std::collections::HashMap<(u8, i64), (f64, usize)> = Default::default();
    let mut texts = 0;
    let mut first_in_range = None;
    // Whether the range leaves out records before it: only then can the arming be lost.
    let mut cut = false;
    for (k, (pos, id)) in sc.records.iter().enumerate() {
        let f = sc.fmts[id as usize].as_ref().unwrap();
        let body = &data[pos + 3..pos + f.len];
        let t = f.time_field.map(|(i, scale)| decode_num(f.format[i], body, f.offsets[i]) * scale);
        let in_range = t.is_some_and(|t| t >= t0 && t <= t1);
        let kind = kinds[id as usize];
        let before = t.is_some_and(|t| t < t0);
        cut |= before;
        keep[k] = if in_range {
            rep.in_range += 1;
            first_in_range.get_or_insert(k);
            true
        } else {
            let context = match kind {
                Kind::Always => true,
                Kind::Plan => before,
                Kind::Text => {
                    texts += 1;
                    before && texts <= BOOT_TEXT
                }
                Kind::State => {
                    if let (true, Some(t)) = (before, t) {
                        let ty = f.columns.iter().position(|c| c == "Type");
                        let ty = ty.map_or(0, |i| decode_num(f.format[i], body, f.offsets[i]) as i64);
                        let e = last_state.entry((id, ty)).or_insert((t, k));
                        if t >= e.0 {
                            *e = (t, k);
                        }
                    }
                    false
                }
                // A record with no time (the format table) can't be placed: kept.
                Kind::Other => t.is_none(),
            };
            context
        };
        if in_range && kind == Kind::Text {
            texts += 1;
        }
    }
    for (_, k) in last_state.into_values() {
        keep[k] = true;
    }
    let arming = if cut { arming_at_start(data, &sc, t0) } else { None };
    if let Some(Arming::Kept(k)) = arming {
        keep[k] = true;
    }
    // Where a record that says the vehicle is armed goes: before the first in range.
    let armed_record = match arming {
        Some(Arming::Write(rec)) => Some((rec, first_in_range)),
        _ => None,
    };
    for (k, (pos, id)) in sc.records.iter().enumerate() {
        if let Some((rec, Some(at))) = &armed_record {
            if *at == k {
                out.write_all(rec)?;
                rep.context += 1;
            }
        }
        if keep[k] {
            let f = sc.fmts[id as usize].as_ref().unwrap();
            let rec = &data[pos..pos + f.len];
            // A format described after the range (a message first logged later) would
            // stretch the slice's time span to it: its time means nothing, so it is moved
            // to the end of the range.
            if let (Kind::Always, Some((i, scale))) = (kinds[id as usize], f.time_field) {
                if f.format[i] == 'Q' && decode_num('Q', &rec[3..], f.offsets[i]) * scale > t1 {
                    let mut rec = rec.to_vec();
                    let o = 3 + f.offsets[i];
                    rec[o..o + 8].copy_from_slice(&((t1 / scale) as u64).to_le_bytes());
                    out.write_all(&rec)?;
                    continue;
                }
            }
            out.write_all(rec)?;
        }
    }
    let kept = keep.iter().filter(|k| **k).count();
    rep.context += kept - rep.in_range;
    rep.dropped = sc.records.len() - kept;
    Ok(rep)
}

/// How a slice shows that the vehicle was armed at its start.
enum Arming {
    /// The last arming record before the range (an `EV`: `ARM` is kept as state anyway).
    Kept(usize),
    /// A record to write at the start: the log never logged the arming (logging starts
    /// at arming by default, `LOG_DISARMED` = 0), so a reader can tell it was armed only
    /// by the disarm that comes later, which a slice may not hold.
    Write(Vec<u8>),
}

/// The arming state at `t0`, as the reader works it out: from `ARM` records if the log has
/// any, else from `EV` 10 (armed) and 11 (disarmed); a disarm with no arming before it
/// means armed since the log began. `None` when the slice needs nothing more.
fn arming_at_start(data: &[u8], sc: &crate::Scan, t0: f64) -> Option<Arming> {
    let field = |f: &Fmt, name: &str| f.columns.iter().position(|c| c == name);
    let id_of = |name: &str| (0..256).find(|&i| sc.fmts[i].as_ref().is_some_and(|f| f.name == name));
    // Arming records: (time, armed, index, offset), in time order.
    let mut records: Vec<(f64, bool, usize, usize)> = Vec::new();
    let collect = |id: usize, state: &str, map: &dyn Fn(f64) -> Option<bool>, out: &mut Vec<_>| {
        let f = sc.fmts[id].as_ref().unwrap();
        let (Some((ti, scale)), Some(si)) = (f.time_field, field(f, state)) else { return };
        for (k, (pos, rid)) in sc.records.iter().enumerate() {
            if rid as usize == id {
                let body = &data[pos + 3..pos + f.len];
                if let Some(armed) = map(decode_num(f.format[si], body, f.offsets[si])) {
                    out.push((decode_num(f.format[ti], body, f.offsets[ti]) * scale, armed, k, pos));
                }
            }
        }
    };
    let arm = id_of("ARM");
    if let Some(id) = arm {
        collect(id, "ArmState", &|v| Some(v != 0.0), &mut records);
    }
    let from_arm = !records.is_empty();
    if !from_arm {
        let ev = id_of("EV")?;
        collect(ev, "Id", &|v| (v == 10.0 || v == 11.0).then_some(v == 10.0), &mut records);
    }
    records.sort_by(|a, b| a.0.total_cmp(&b.0));
    let before = records.iter().rev().find(|r| r.0 < t0);
    match before {
        // `ARM` before the range is kept as state; an `EV` must be kept here.
        Some(&(_, _, k, _)) => (!from_arm).then_some(Arming::Kept(k)),
        None => {
            let &(_, armed, _, pos) = records.iter().find(|r| r.0 >= t0)?;
            if armed {
                return None;
            }
            // Armed since the log began: the disarm that ends it, made an arming at `t0`.
            let f = sc.fmts[data[pos + 2] as usize].as_ref().unwrap();
            let mut rec = data[pos..pos + f.len].to_vec();
            // A value written as its field's type gives it; false for a field that can't
            // hold a number (a custom format's string or array), so nothing is written.
            let mut set = |name: &str, v: &str| {
                let Some(i) = field(f, name) else { return true };
                let c = f.format[i];
                let mut b = Vec::new();
                if crate::is_str(c) || c == 'a' || crate::convert::encode_field(&mut b, c, v).is_err() {
                    return false;
                }
                let o = 3 + f.offsets[i];
                rec[o..o + b.len()].copy_from_slice(&b);
                true
            };
            let (ti, scale) = f.time_field?;
            if f.format[ti] != 'Q' {
                return None;
            }
            let ok = set(&f.columns[ti], &((t0 / scale).round() as u64).to_string())
                && if from_arm {
                    // ArduPilot's AP_Arming::Method::UNKNOWN for the method.
                    set("ArmState", "1") && set("Forced", "0") && set("Method", "100")
                } else {
                    set("Id", "10")
                };
            ok.then_some(Arming::Write(rec))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FMT_ID;

    fn fmt(id: u8, name: &str, format: &str, cols: &str) -> Vec<u8> {
        let len = 3 + format.chars().map(|c| crate::type_size(c).unwrap()).sum::<usize>();
        let mut r = vec![0xA3, 0x95, FMT_ID, id, len as u8];
        let pad = |s: &str, n: usize| {
            let mut v = s.as_bytes().to_vec();
            v.resize(n, 0);
            v
        };
        r.extend(pad(name, 4));
        r.extend(pad(format, 16));
        r.extend(pad(cols, 64));
        r
    }

    fn rec(id: u8, t_us: u64, rest: &[u8]) -> Vec<u8> {
        let mut r = vec![0xA3, 0x95, id];
        r.extend(t_us.to_le_bytes());
        r.extend(rest);
        r
    }

    #[test]
    fn keeps_the_range_and_its_context() {
        let mut d = Vec::new();
        d.extend(fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns"));
        d.extend(fmt(130, "ATT", "Qf", "TimeUS,Roll"));
        d.extend(fmt(131, "MODE", "QB", "TimeUS,Mode"));
        d.extend(fmt(132, "PARM", "QNf", "TimeUS,Name,Value"));
        d.extend(fmt(133, "CMD", "QH", "TimeUS,CNum"));
        d.extend(fmt(134, "ORGN", "QB", "TimeUS,Type"));
        let mut parm = vec![0u8; 16];
        parm[..3].copy_from_slice(b"X_Y");
        parm.extend(1f32.to_le_bytes());
        d.extend(rec(132, 1_000_000, &parm));
        d.extend(rec(133, 1_500_000, &1u16.to_le_bytes()));
        d.extend(rec(134, 1_600_000, &[0]));
        d.extend(rec(134, 1_700_000, &[1]));
        // Out of file order (a clock step): the later mode is first in the file.
        for (t, m) in [(3_000_000, 10u8), (2_000_000, 0)] {
            d.extend(rec(131, t, &[m]));
        }
        for t in 0..10u64 {
            d.extend(rec(130, t * 1_000_000, &(t as f32).to_le_bytes()));
        }
        d.extend(rec(131, 8_000_000, &[11]));
        // A format's units described late: kept, timed at the end of the range.
        d.extend(fmt(135, "FMTU", "QBNN", "TimeUS,FmtType,UnitIds,MultIds"));
        let mut u = vec![130u8];
        u.extend([0u8; 32]);
        d.extend(rec(135, 9_500_000, &u));
        let (out, rep) = slice(&d, 4.0, 6.0).unwrap();
        let log = crate::parse_bin(&out).unwrap();
        assert_eq!(log.messages["ATT"].num("Roll").as_deref().unwrap(), &[4.0, 5.0, 6.0]);
        // The mode in effect when the range starts, not the one after it.
        assert_eq!(log.messages["MODE"].num("Mode").as_deref().unwrap(), &[10.0]);
        assert_eq!(log.messages["CMD"].len(), 1);
        assert_eq!(log.messages.values().filter(|t| t.base == "ORGN").map(|t| t.len()).sum::<usize>(), 2);
        assert!(log.messages.contains_key("PARM"));
        assert_eq!(rep, SliceReport { in_range: 3, context: 5 + 8, dropped: 9 });
        assert_eq!(log.t_max, 6.0);
        assert!(slice(&d, 6.0, 4.0).is_err());
        assert!(slice(&d, f64::NAN, 4.0).is_err());
    }

    /// A log of ATT once a second for 10 s, with `extra` records.
    fn log_with(formats: &[(u8, &str, &str, &str)], extra: &[(u8, u64, Vec<u8>)]) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend(fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns"));
        d.extend(fmt(130, "ATT", "Qf", "TimeUS,Roll"));
        for &(id, name, format, cols) in formats {
            d.extend(fmt(id, name, format, cols));
        }
        let mut recs: Vec<(u64, Vec<u8>)> =
            (0..10u64).map(|t| (t * 1_000_000, rec(130, t * 1_000_000, &(t as f32).to_le_bytes()))).collect();
        recs.extend(extra.iter().map(|(id, t, rest)| (*t, rec(*id, *t, rest))));
        recs.sort_by_key(|r| r.0);
        recs.into_iter().for_each(|(_, r)| d.extend(r));
        d
    }

    fn arming(log: &logcore::Log) -> Vec<(f64, logcore::EventKind)> {
        use logcore::EventKind::{Arm, Disarm};
        log.events.iter().filter(|e| matches!(e.kind, Arm | Disarm)).map(|e| (e.time, e.kind)).collect()
    }

    const ARM: (u8, &str, &str, &str) = (140, "ARM", "QBIBB", "TimeUS,ArmState,ArmChecks,Forced,Method");
    const EV: (u8, &str, &str, &str) = (141, "EV", "QB", "TimeUS,Id");

    /// Logging started at arming: only the disarm is logged. A slice from the middle is
    /// armed from its start, by an ARM record written there.
    #[test]
    fn armed_since_the_log_began() {
        use logcore::EventKind::Arm;
        let disarm = |t: u64| (140, t, [vec![0], 7u32.to_le_bytes().to_vec(), vec![0, 13]].concat());
        let d = log_with(&[ARM, EV], &[disarm(8_000_000)]);
        let (out, rep) = slice(&d, 3.0, 6.0).unwrap();
        let log = crate::parse_bin(&out).unwrap();
        assert_eq!(arming(&log), [(3.0, Arm)]);
        assert_eq!(log.events.iter().find(|e| e.kind == Arm).unwrap().desc, "ARMED (method 100)");
        assert_eq!(log.messages["ARM"].num("ArmChecks").as_deref().unwrap(), &[7.0], "the log's arming checks");
        assert_eq!(rep.in_range, 4);
        assert_eq!(log.t_min, 3.0);
        // The slice holds the disarm: armed from its start to it.
        let log = crate::parse_bin(&slice(&d, 3.0, 9.0).unwrap().0).unwrap();
        assert_eq!(arming(&log), [(3.0, Arm), (8.0, logcore::EventKind::Disarm)]);
        // Disarmed before the slice: the disarm is its state at the start, nothing written.
        let log = crate::parse_bin(&slice(&d, 8.5, 9.0).unwrap().0).unwrap();
        assert_eq!(arming(&log), [(8.0, logcore::EventKind::Disarm)]);
    }

    /// A log with arming as EV records only (older firmware): the last before the range is
    /// kept, and an arming never logged is written as an EV.
    #[test]
    fn armed_from_ev_records() {
        use logcore::EventKind::{Arm, Disarm};
        let ev = |t: u64, id: u8| (141, t, vec![id]);
        let d = log_with(&[EV], &[ev(1_000_000, 10), ev(5_000_000, 11), ev(7_000_000, 10)]);
        let log = crate::parse_bin(&slice(&d, 3.0, 4.0).unwrap().0).unwrap();
        assert_eq!(arming(&log), [(1.0, Arm)], "the arming before the range, kept");
        let log = crate::parse_bin(&slice(&d, 5.5, 6.0).unwrap().0).unwrap();
        assert_eq!(arming(&log), [(5.0, Disarm)], "disarmed at the start");
        let d = log_with(&[EV], &[ev(5_000_000, 11)]);
        let log = crate::parse_bin(&slice(&d, 3.0, 4.0).unwrap().0).unwrap();
        assert_eq!(arming(&log), [(3.0, Arm)]);
    }

    /// A range from the log's start leaves nothing out: nothing written, and the log keeps
    /// its start. A custom ARM format writes the state as its fields' types hold it, and
    /// one that can't hold it writes nothing.
    #[test]
    fn armed_from_the_start_and_custom_formats() {
        use logcore::EventKind::{Arm, Disarm};
        let disarm = |t: u64| (140, t, [vec![0], 7u32.to_le_bytes().to_vec(), vec![0, 13]].concat());
        let d = log_with(&[ARM], &[disarm(8_000_000)]);
        let whole = crate::parse_bin(&d).unwrap();
        for t0 in [-5.0, 0.0] {
            let log = crate::parse_bin(&slice(&d, t0, 9.0).unwrap().0).unwrap();
            assert_eq!(log.messages["ARM"].len(), 1, "from {t0}: no ARM written");
            assert_eq!((log.t_min, log.t_max), (whole.t_min, whole.t_max), "from {t0}");
        }
        // ArmState as a float: 1.0 written, read as armed.
        let float = (140, "ARM", "Qf", "TimeUS,ArmState");
        let d = log_with(&[float], &[(140, 8_000_000, 0f32.to_le_bytes().to_vec())]);
        let log = crate::parse_bin(&slice(&d, 3.0, 9.0).unwrap().0).unwrap();
        assert_eq!(log.messages["ARM"].num("ArmState").as_deref().unwrap(), &[1.0, 0.0]);
        assert_eq!(arming(&log), [(3.0, Arm), (8.0, Disarm)]);
        // ArmState as a string: no number to write, so nothing is.
        let string = (140, "ARM", "QZ", "TimeUS,ArmState");
        let mut name = b"0".to_vec();
        name.resize(64, 0);
        let d = log_with(&[string], &[(140, 8_000_000, name)]);
        let log = crate::parse_bin(&slice(&d, 3.0, 9.0).unwrap().0).unwrap();
        assert_eq!(log.messages["ARM"].len(), 1);
    }

    /// Armed before the range with an ARM record: that record is kept, nothing written.
    #[test]
    fn armed_with_a_logged_arm() {
        use logcore::EventKind::Arm;
        let arm = |t: u64| (140, t, [vec![1], 0u32.to_le_bytes().to_vec(), vec![0, 1]].concat());
        let d = log_with(&[ARM], &[arm(1_000_000)]);
        let (out, _) = slice(&d, 3.0, 6.0).unwrap();
        let log = crate::parse_bin(&out).unwrap();
        assert_eq!(arming(&log), [(1.0, Arm)]);
        assert_eq!(log.messages["ARM"].len(), 1);
    }
}
