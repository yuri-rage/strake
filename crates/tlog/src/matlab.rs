//! A .tlog as a MATLAB MAT-file, in the layout Mission Planner writes for one
//! (`ExtLibs/Utilities/MatLab.cs`, `tlog`), so scripts written for its files read these.
//!
//! Each field of each message is a matrix, `field_mavlink_message_t` (`roll_mavlink_attitude_t`),
//! with a row per message: when it was received, as a MATLAB date number (days from year 0,
//! in this computer's time zone, to the millisecond), then the field's value. Arrays and text
//! are left out, as are ground stations' heartbeats. The messages of every system and
//! component are together, as Mission Planner has them.
//!
//! The matrices are written without the log in memory (see [`logcore::mat::write_matrices`]).

use crate::{walk, Found, MsgDef, Scan};
use logcore::mat;
use std::collections::HashMap;
use std::io::{self, Write};

/// What an export wrote.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TlogMatReport {
    /// Messages written (ground stations' heartbeats are not).
    pub messages: usize,
    pub variables: usize,
}

/// MATLAB's date number of 1970-01-01.
const UNIX_EPOCH_DATENUM: f64 = 719_529.0;

/// Memory for one part of the matrices.
const BUDGET: usize = 512 << 20;

/// Write the tlog `data` as a MAT-file to `out`. `utc_offset(t)` is the time zone's offset
/// from UTC, in seconds, at Unix time `t` (seconds). Fails for a matrix over 4 GiB, which the
/// format can't hold, before anything is written.
pub fn tlog_to_mat_to(
    data: &[u8],
    dialect: &crate::Dialect,
    utc_offset: impl Fn(i64) -> i64,
    out: &mut impl Write,
) -> io::Result<TlogMatReport> {
    tlog_to_mat_with(data, dialect, utc_offset, out, BUDGET)
}

/// A receive time (Unix µs) as a local MATLAB date number, to the millisecond.
fn datenum(us: i64, utc_offset: &impl Fn(i64) -> i64) -> f64 {
    let ms = us.div_euclid(1000);
    let local = ms + utc_offset(ms.div_euclid(1000)) * 1000;
    UNIX_EPOCH_DATENUM + local as f64 / 86_400_000.0
}

/// Every message the export keeps, in order: its id, definition, payload (zero-filled to
/// its full length) and receive time.
fn messages(data: &[u8], defs: &HashMap<u32, MsgDef>, mut on: impl FnMut(u32, &MsgDef, &[u8], i64)) {
    let mut payload = Vec::new();
    walk(data, defs, |f| {
        let Found::Frame(Scan::Frame { hlen, plen, msgid, .. }, pos, ts) = f else { return };
        let def = &defs[&msgid];
        payload.clear();
        payload.extend_from_slice(&data[pos + hlen..pos + hlen + plen]);
        payload.resize(def.len.max(plen), 0);
        // A ground station's heartbeat (MAV_TYPE_GCS).
        if msgid == 0 && def.fields.iter().any(|f| f.name == "type" && payload[f.offset] == 6) {
            return;
        }
        on(msgid, def, &payload, ts);
    });
}

fn tlog_to_mat_with(
    data: &[u8],
    dialect: &crate::Dialect,
    utc_offset: impl Fn(i64) -> i64,
    out: &mut impl Write,
    budget: usize,
) -> io::Result<TlogMatReport> {
    let defs = &dialect.defs;
    // Each message's matrices (the first of its fields'), and their rows, as first seen.
    let mut first: HashMap<u32, usize> = HashMap::new();
    let mut matrices: Vec<mat::Matrix> = Vec::new();
    let mut report = TlogMatReport::default();
    messages(data, defs, |id, def, _, _| {
        report.messages += 1;
        let k = *first.entry(id).or_insert_with(|| {
            let k = matrices.len();
            let msg = format!("mavlink_{}_t", def.name.to_ascii_lowercase());
            for f in def.fields.iter().filter(|f| f.array == 1) {
                matrices.push(mat::Matrix { name: format!("{}_{msg}", f.name), rows: 0, cols: 2 });
            }
            k
        });
        for m in &mut matrices[k..k + def.fields.iter().filter(|f| f.array == 1).count()] {
            m.rows += 1;
        }
    });
    if report.messages == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "no MAVLink messages"));
    }
    mat::check_sizes(&matrices).map_err(|e| io::Error::new(e.kind(), format!("{e}: export a slice of the log")))?;
    out.write_all(&mat::header("MATLAB 5.0 MAT-file, written by Strake from an ArduPilot telemetry log"))?;
    mat::write_matrices(out, &matrices, budget, |put| {
        messages(data, defs, |id, def, payload, ts| {
            let Some(&k) = first.get(&id) else { return };
            let t = datenum(ts, &utc_offset);
            for (i, f) in def.fields.iter().filter(|f| f.array == 1).enumerate() {
                let v = f.ty.read(&payload[f.offset..]);
                put(k + i, &|c| if c == 0 { t } else { v });
            }
        })
    })?;
    report.variables = matrices.len();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_mission_planners_layout() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.tlog");
        let data = std::fs::read(path).unwrap();
        let dialect = crate::Dialect::bundled().clone();
        let mut whole = Vec::new();
        let r = tlog_to_mat_to(&data, &dialect, |_| -3600, &mut whole).unwrap();
        let mut parts = Vec::new();
        tlog_to_mat_with(&data, &dialect, |_| -3600, &mut parts, 64 << 10).unwrap();
        assert!(parts == whole, "written in parts");
        let vars = mat::variables(&whole);
        assert_eq!(vars.len(), r.variables);
        // ATTITUDE's frames, with their times.
        let att: Vec<i64> = crate::frames(&data, &dialect)
            .into_iter()
            .filter(|(_, f)| crate::frame_parts(f).is_some_and(|p| p.0 == 30))
            .map(|(t, _)| t)
            .collect();
        let roll = vars.iter().find(|v| v.name == "roll_mavlink_attitude_t").unwrap();
        assert_eq!((roll.rows, roll.cols), (att.len(), 2));
        // Local time (an hour behind UTC here) to the millisecond, as a date number.
        let want = 719_529.0 + (att[0].div_euclid(1000) - 3_600_000) as f64 / 86_400_000.0;
        assert_eq!(roll.values[0], want);
        // No arrays or text; no ground station's heartbeats.
        assert!(vars
            .iter()
            .all(|v| v.name != "text_mavlink_statustext_t" && v.name != "q_mavlink_attitude_quaternion_t"));
        let ty = vars.iter().find(|v| v.name == "type_mavlink_heartbeat_t").unwrap();
        assert!(ty.values[ty.rows..].iter().all(|&t| t != 6.0));
    }

    #[test]
    fn date_numbers_are_matlabs() {
        // datenum(2003, 10, 31, 18, 0, 0) = 731885.75 (MATLAB's documentation)
        let us = 1_067_623_200_000_000;
        assert_eq!(datenum(us, &|_| 0), 731_885.75);
    }
}
