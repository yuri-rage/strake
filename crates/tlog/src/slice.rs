//! A time slice of a MAVLink telemetry log (`.tlog`): the frames in a time range, plus the
//! context a reader needs before the range (parameters, mission/fence/rally items, boot
//! status text, and the latest heartbeat/version/origin/home/mission-current per sender).

use crate::{crc, start_stamp, x25, Dialect, Error, START_STAMPS};
use std::collections::HashMap;

/// Messages kept in full from before `t0` so parameter and mission state can be rebuilt.
const CONTEXT_ALL: &[&str] =
    &["PARAM_VALUE", "MISSION_COUNT", "MISSION_ITEM", "MISSION_ITEM_INT", "FENCE_POINT", "RALLY_POINT"];

/// Messages where only the last frame before `t0` per `(msgid, sys, comp)` is kept.
const CONTEXT_LAST: &[&str] =
    &["HEARTBEAT", "AUTOPILOT_VERSION", "MISSION_CURRENT", "HOME_POSITION", "GPS_GLOBAL_ORIGIN"];

/// Boot banner: the first `STATUSTEXT` frames before `t0` are kept.
const BOOT_TEXT: usize = 20;

/// What [`slice()`] kept.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SliceReport {
    /// Frames in the time range.
    pub in_range: usize,
    /// Frames from before the range kept for context (parameters, plans, state).
    pub context: usize,
    /// Frames dropped.
    pub dropped: usize,
}

struct FrameMeta {
    pos: usize,
    total: usize,
    ts: i64,
    msgid: u32,
    sys: u8,
    comp: u8,
}

/// Keep the MAVLink frames of `data` timed in `t0..=t1` (seconds from the log's start, as
/// [`parse`](crate::parse) finds it) plus context frames from before `t0`. Context frames have their 8-byte
/// timestamp rewritten to `start + t0 * 1e6` so the slice starts cleanly at `t0`.
pub fn slice(data: &[u8], dialect: &Dialect, t0: f64, t1: f64) -> Result<(Vec<u8>, SliceReport), Error> {
    if !(t0.is_finite() && t1.is_finite() && t0 <= t1) {
        return Err(Error::Format("the time range must be two numbers, start before end".into()));
    }
    let defs = &dialect.defs;
    let mut frames: Vec<FrameMeta> = Vec::new();
    let mut pos = 8usize;
    let n = data.len();
    while pos + 8 <= n {
        let magic = data[pos];
        let (hlen, plen, msgid, sys, comp, sig) = match magic {
            0xFD if pos + 10 <= n => {
                let plen = data[pos + 1] as usize;
                let id = data[pos + 7] as u32 | (data[pos + 8] as u32) << 8 | (data[pos + 9] as u32) << 16;
                let flags = data[pos + 2];
                if flags & !1 != 0 {
                    pos += 1;
                    continue;
                }
                let sig = if flags & 1 != 0 { 13 } else { 0 };
                (10, plen, id, data[pos + 5], data[pos + 6], sig)
            }
            0xFE if pos + 6 <= n => (6, data[pos + 1] as usize, data[pos + 5] as u32, data[pos + 3], data[pos + 4], 0),
            _ => {
                pos += 1;
                continue;
            }
        };
        let total = hlen + plen + 2 + sig;
        if pos + total > n {
            pos += 1;
            continue;
        }
        let Some(def) = defs.get(&msgid) else {
            pos += 1;
            continue;
        };
        let frame = &data[pos + 1..pos + hlen + plen];
        let c = x25(crc(frame, 0xFFFF), def.crc_extra);
        let got = u16::from_le_bytes([data[pos + hlen + plen], data[pos + hlen + plen + 1]]);
        if c != got {
            pos += 1;
            continue;
        }
        let ts = u64::from_be_bytes(data[pos - 8..pos].try_into().unwrap()) as i64;
        frames.push(FrameMeta { pos, total, ts, msgid, sys, comp });
        pos += total + 8;
    }
    if frames.is_empty() {
        return Err(Error::Format("no valid MAVLink frames".into()));
    }

    // The start the times of the open log are measured from: not a corrupt first timestamp.
    let stamps: Vec<i64> = frames.iter().take(START_STAMPS).map(|f| f.ts).collect();
    let start = start_stamp(&stamps);
    let ts_start = start.wrapping_add((t0 * 1e6).round() as i64);
    let ts_start_bytes = (ts_start as u64).to_be_bytes();

    // 0 = drop, 1 = keep as context (timestamp rewritten), 2 = keep in range (original timestamp).
    let mut keep = vec![0u8; frames.len()];
    // The latest state message before the range per source: latest in time, as frames can
    // be out of file order (ties: later in file).
    let mut last_state: HashMap<(u32, u8, u8), (f64, usize)> = HashMap::new();
    let mut texts = 0usize;
    let mut rep = SliceReport::default();

    for (k, f) in frames.iter().enumerate() {
        let t = f.ts.wrapping_sub(start) as f64 * 1e-6;
        if t >= t0 && t <= t1 {
            keep[k] = 2;
            rep.in_range += 1;
        } else if t < t0 {
            let name = defs[&f.msgid].name.as_str();
            if CONTEXT_ALL.contains(&name) {
                keep[k] = 1;
            } else if CONTEXT_LAST.contains(&name) {
                let e = last_state.entry((f.msgid, f.sys, f.comp)).or_insert((t, k));
                if t >= e.0 {
                    *e = (t, k);
                }
            } else if name == "STATUSTEXT" {
                texts += 1;
                if texts <= BOOT_TEXT {
                    keep[k] = 1;
                }
            }
        }
    }
    for (_, k) in last_state.into_values() {
        keep[k] = 1;
    }

    let mut out = Vec::new();
    for (k, f) in frames.iter().enumerate() {
        match keep[k] {
            0 => rep.dropped += 1,
            1 => {
                rep.context += 1;
                out.extend_from_slice(&ts_start_bytes);
                out.extend_from_slice(&data[f.pos..f.pos + f.total]);
            }
            _ => {
                out.extend_from_slice(&data[f.pos - 8..f.pos + f.total]);
            }
        }
    }
    Ok((out, rep))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    fn make_frame(d: &Dialect, id: u32, sys: u8, comp: u8, payload: &[u8], ts_us: u64) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&ts_us.to_be_bytes());
        let mut p = payload.to_vec();
        while p.len() > 1 && *p.last().unwrap() == 0 {
            p.pop();
        }
        out.extend_from_slice(&[0xFD, p.len() as u8, 0, 0, 0, sys, comp]);
        out.extend_from_slice(&id.to_le_bytes()[..3]);
        out.extend_from_slice(&p);
        let c = x25(crc(&out[9..], 0xFFFF), d.defs[&id].crc_extra);
        out.extend_from_slice(&c.to_le_bytes());
        out
    }

    /// A slice is measured from the start the open log shows, also when the first frame's
    /// timestamp is corrupt.
    #[test]
    fn a_corrupt_first_timestamp_slices_the_same_range() {
        let d = Dialect::bundled();
        let t0 = 1_700_000_000_000_000u64;
        let hb = [0, 0, 0, 0, 2, 3, 0, 0, 3];
        for bad in [0u64, 12_345, t0 + 3_000_000_000_000, u64::MAX] {
            let mut raw = make_frame(d, 0, 1, 1, &hb, bad);
            for k in 1..=20 {
                raw.extend(make_frame(d, 0, 1, 1, &hb, t0 + k * 1_000_000));
            }
            let times = &parse(&raw, d).unwrap().messages["HEARTBEAT"].time;
            let want = times.iter().filter(|t| (5.0..=10.0).contains(*t)).count();
            let (sliced, rep) = slice(&raw, d, 5.0, 10.0).unwrap();
            assert_eq!((rep.in_range, want), (6, 6), "bad {bad}");
            let log = parse(&sliced, d).unwrap();
            assert_eq!(log.utc_offset, Some((t0 + 6_000_000) as f64 * 1e-6), "bad {bad}");
        }
    }

    #[test]
    fn slices_range_and_preserves_prior_state() {
        let d = Dialect::from_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mavlink")).unwrap();
        let d = &d;
        let t0 = 1_700_000_000_000_000u64;
        let mut raw = Vec::new();

        // t = 0.0: HEARTBEAT (Quadrotor, ArduPilot, STABILIZE, disarmed)
        let mut hb0 = vec![0u8; 9];
        hb0[4] = 2;
        hb0[5] = 3;
        raw.extend(make_frame(d, 0, 1, 1, &hb0, t0));

        // t = 0.5: PARAM_VALUE (id 22)
        let mut pv = vec![0u8; 25];
        pv[0..4].copy_from_slice(&42.5f32.to_le_bytes());
        pv[4..6].copy_from_slice(&1u16.to_le_bytes());
        pv[6..8].copy_from_slice(&0u16.to_le_bytes());
        pv[8..18].copy_from_slice(b"TEST_PARAM");
        pv[24] = 9; // REAL32
        raw.extend(make_frame(d, 22, 1, 1, &pv, t0 + 500_000));

        // t = 1.0: MISSION_COUNT (id 44) = 1, MISSION_ITEM_INT (id 73)
        let mut mc = vec![0u8; 5];
        mc[0..2].copy_from_slice(&1u16.to_le_bytes());
        raw.extend(make_frame(d, 44, 1, 1, &mc, t0 + 1_000_000));
        let mut mi = vec![0u8; 38];
        mi[16..20].copy_from_slice(&300_000_000i32.to_le_bytes());
        mi[20..24].copy_from_slice(&(-970_000_000i32).to_le_bytes());
        mi[24..28].copy_from_slice(&100.0f32.to_le_bytes());
        mi[28..30].copy_from_slice(&0u16.to_le_bytes()); // seq 0
        mi[30..32].copy_from_slice(&16u16.to_le_bytes()); // NAV_WAYPOINT
        mi[34] = 3; // GLOBAL_RELATIVE_ALT
        raw.extend(make_frame(d, 73, 1, 1, &mi, t0 + 1_050_000));

        // t = 2.0: HEARTBEAT (LOITER, armed) — this should win as the last state before t=5.0
        let mut hb1 = vec![0u8; 9];
        hb1[0..4].copy_from_slice(&5u32.to_le_bytes()); // LOITER
        hb1[4] = 2; // QUADROTOR
        hb1[5] = 3; // ARDUPILOTMEGA
        hb1[6] = 128; // SAFETY_ARMED
        raw.extend(make_frame(d, 0, 1, 1, &hb1, t0 + 2_000_000));
        // t = 1.5, after it in the file (out of order): older, so dropped, not the state.
        raw.extend(make_frame(d, 0, 1, 1, &hb0, t0 + 1_500_000));

        // t = 2.5: STATUSTEXT (id 253) boot banner
        let mut st = vec![0u8; 54];
        st[0] = 6; // INFO
        st[1..10].copy_from_slice(b"ArduPilot");
        raw.extend(make_frame(d, 253, 1, 1, &st, t0 + 2_500_000));

        // ATTITUDE (id 30) at t = 1.0 (drop), t = 6.0 (keep), t = 8.0 (keep), t = 15.0 (drop)
        for (dt, roll) in [(1_000_000, 0.1f32), (6_000_000, 0.2), (8_000_000, 0.3), (15_000_000, 0.4)] {
            let mut att = vec![0u8; 28];
            att[4..8].copy_from_slice(&roll.to_le_bytes());
            raw.extend(make_frame(d, 30, 1, 1, &att, t0 + dt));
        }

        let (sliced, rep) = slice(&raw, d, 5.0, 10.0).unwrap();
        assert_eq!(rep.in_range, 2);
        assert_eq!(rep.context, 5); // hb1, pv, mc, mi, st
        assert_eq!(rep.dropped, 4); // hb0, hb0@1.5, att@1, att@15

        let log = parse(&sliced, d).unwrap();
        assert_eq!(log.messages["ATTITUDE"].len(), 2);
        assert!((log.messages["ATTITUDE"].time[0] - 1.0).abs() < 1e-6);
        assert!((log.messages["ATTITUDE"].time[1] - 3.0).abs() < 1e-6);
        assert_eq!(log.params.get("TEST_PARAM").map(|p| p.value), Some(42.5));
        assert_eq!(log.plans.get(logcore::PlanKind::Mission).len(), 1);
        assert_eq!(log.modes.last().map(|m| m.name.as_str()), Some("LOITER"));
        assert!(log.events.iter().any(|e| e.kind == logcore::EventKind::Arm), "{:?}", log.events);
        assert_eq!(log.text.len(), 1);
        assert_eq!(log.text[0].text, "ArduPilot");
    }
}
