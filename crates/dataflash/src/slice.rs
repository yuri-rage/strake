//! A time slice of a binary log: the records in a time range, plus what a reader needs to
//! make sense of them, so a smaller file can be shared for one incident.

use crate::{decode_num, scan, Error};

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
    for (k, &(pos, id)) in sc.records.iter().enumerate() {
        let f = sc.fmts[id as usize].as_ref().unwrap();
        let body = &data[pos + 3..pos + f.len];
        let t = f.time_field.map(|(i, scale)| decode_num(f.format[i], body, f.offsets[i]) * scale);
        let in_range = t.is_some_and(|t| t >= t0 && t <= t1);
        let kind = kinds[id as usize];
        let before = t.is_some_and(|t| t < t0);
        keep[k] = if in_range {
            rep.in_range += 1;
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
    let mut out = Vec::new();
    for (k, &(pos, id)) in sc.records.iter().enumerate() {
        if keep[k] {
            let f = sc.fmts[id as usize].as_ref().unwrap();
            let start = out.len();
            out.extend_from_slice(&data[pos..pos + f.len]);
            // A format described after the range (a message first logged later) would
            // stretch the slice's time span to it: its time means nothing, so it is moved
            // to the end of the range.
            if let (Kind::Always, Some((i, scale))) = (kinds[id as usize], f.time_field) {
                let o = start + 3 + f.offsets[i];
                if f.format[i] == 'Q' && decode_num('Q', &out[start + 3..], f.offsets[i]) * scale > t1 {
                    out[o..o + 8].copy_from_slice(&((t1 / scale) as u64).to_le_bytes());
                }
            }
        }
    }
    let kept = keep.iter().filter(|k| **k).count();
    rep.context = kept - rep.in_range;
    rep.dropped = sc.records.len() - kept;
    Ok((out, rep))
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
}
