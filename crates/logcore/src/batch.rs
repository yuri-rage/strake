//! IMU batch samples (DataFlash `ISBH` / `ISBD`) as ordinary time series.
//!
//! The batch sampler (`INS_LOG_BAT_MASK`) logs bursts of consecutive raw IMU samples, by
//! default 1024 at a time, for frequency analysis such as setting up a harmonic notch.
//! Each burst is an `ISBH` header (sensor type and instance, sample rate, scale and the
//! first sample's time) followed by `ISBD` rows of 32 samples per axis. Unpacked here into
//! one table per sensor, `ISBG[i]` (gyro, rad/s) and `ISBA[i]` (accel, m/s/s), each sample
//! at its own time. Bursts are separate: there are gaps between them.
//!
//! An instance at or above the number of IMUs is post-filter data, logged when
//! `INS_LOG_BAT_OPT` asks for samples both before and after filtering (see
//! [`crate::Log::imu_sample_source`]).

use crate::{Column, FieldMeta, Log, MsgTable};
use std::collections::HashMap;

/// Whether IMU samples were logged before or after the gyro filters (low-pass and notches).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterStage {
    Before,
    After,
}

impl Log {
    /// How many IMUs the vehicle has: instances of `IMU` (at least 1).
    pub fn imu_count(&self) -> usize {
        self.messages.values().filter(|t| t.base == "IMU").count().max(1)
    }

    /// Which IMU a raw sample table's instance is, and whether its samples are from before
    /// or after filtering, from the logging options in effect: `GYR` / `ACC` (raw IMU
    /// logging, `INS_RAW_LOG_OPT`) or `ISBG` / `ISBA` (batch samples, `INS_LOG_BAT_OPT`).
    /// When both are logged, ArduPilot numbers the filtered ones after the IMUs: with two
    /// IMUs, instance 2 is IMU 0 after filtering.
    pub fn imu_sample_source(&self, base: &str, instance: usize) -> (usize, FilterStage) {
        let n = self.imu_count();
        let opt = |p: &str| self.params.get(p).map_or(0, |p| p.value as u32);
        let after_imus = || {
            if instance >= n {
                Some((instance - n, FilterStage::After))
            } else {
                None
            }
        };
        let stage = match base {
            // Bits: 2 = after filtering, 3 = before and after.
            "GYR" | "ACC" => {
                let o = opt("INS_RAW_LOG_OPT");
                if o & 8 != 0 {
                    return after_imus().unwrap_or((instance, FilterStage::Before));
                }
                if o & 4 != 0 {
                    FilterStage::After
                } else {
                    FilterStage::Before
                }
            }
            // Bits: 0 = at the sensor rate, 1 = after filtering, 2 = before and after. After
            // filtering at the sensor rate also alternates with before, numbered as above.
            _ => {
                if let Some((imu, s)) = after_imus() {
                    // ArduPilot labels them so, but sensor-rate samples are logged unfiltered.
                    if self.batch_after_is_unfiltered(base, instance) {
                        return (imu, FilterStage::Before);
                    }
                    return (imu, s);
                }
                let o = opt("INS_LOG_BAT_OPT");
                if o & 2 != 0 && o & 5 == 0 {
                    FilterStage::After
                } else {
                    FilterStage::Before
                }
            }
        };
        (instance, stage)
    }

    /// Whether batch samples numbered as "after filtering" are really unfiltered. With
    /// sensor-rate logging (`INS_LOG_BAT_OPT` bit 0), ArduPilot logs the samples of IMUs
    /// that sample faster than the filters run (fast sampling) straight from the sensor,
    /// whatever the options say. Such samples come faster than the filter rate,
    /// 1 kHz × 2^`INS_GYRO_RATE`, which tells them apart.
    pub fn batch_after_is_unfiltered(&self, base: &str, instance: usize) -> bool {
        let opt = self.params.get("INS_LOG_BAT_OPT").map_or(0, |p| p.value as u32);
        if opt & 1 == 0 || instance < self.imu_count() {
            return false;
        }
        let Some(t) = self.messages.get(&format!("{base}[{instance}]")) else { return false };
        let mut dt: Vec<f64> = t.time.windows(2).take(4096).map(|w| w[1] - w[0]).filter(|d| *d > 0.0).collect();
        if dt.is_empty() {
            return false;
        }
        let mid = dt.len() / 2;
        let rate = 1.0 / *dt.select_nth_unstable_by(mid, f64::total_cmp).1;
        let gyro_rate = self.params.get("INS_GYRO_RATE").map_or(0, |p| p.value as i32).clamp(0, 3);
        rate > 1.5 * 1000.0 * 2f64.powi(gyro_rate)
    }
}

/// Samples per axis in one `ISBD` row.
const PER_ROW: usize = 32;

struct Header {
    gyro: bool,
    instance: u32,
    mul: f64,
    count: usize,
    start: f64,
    rate: f64,
}

/// One table per sensor from the log's `ISBH` / `ISBD` rows, empty if there are none.
pub fn tables(isbh: &MsgTable, isbd: &MsgTable) -> Vec<MsgTable> {
    let (Some(n), Some(ty), Some(inst), Some(mul), Some(cnt), Some(start), Some(rate)) = (
        isbh.num("N"),
        isbh.num("type"),
        isbh.num("instance"),
        isbh.num("mul"),
        isbh.num("smp_cnt"),
        isbh.num("SampleUS"),
        isbh.num("smp_rate"),
    ) else {
        return Vec::new();
    };
    // Bursts by number. The number wraps (16 bits), so a header stands for the data that
    // follows it: a later header with the same number replaces it.
    let header = |i: usize| -> Option<Header> {
        let ok = mul[i].is_finite() && mul[i] > 0.0 && rate[i].is_finite() && rate[i] > 0.0 && start[i].is_finite();
        ok.then(|| Header {
            gyro: ty[i] == 1.0,
            instance: inst[i] as u32,
            mul: mul[i],
            count: cnt[i] as usize,
            start: start[i] * 1e-6,
            rate: rate[i],
        })
    };
    let (Some(dn), Some(seq), Some(xs), Some(ys), Some(zs)) =
        (isbd.num("N"), isbd.num("seqno"), array(isbd, "x"), array(isbd, "y"), array(isbd, "z"))
    else {
        return Vec::new();
    };
    // (gyro, instance) -> (times, x, y, z)
    type Samples = (Vec<f64>, [Vec<f64>; 3]);
    let mut out: HashMap<(bool, u32), Samples> = HashMap::new();
    let mut current: HashMap<u32, Header> = HashMap::new();
    let mut h = 0;
    for r in 0..isbd.len() {
        // Headers logged up to this row, in time order (both tables are sorted).
        while h < isbh.len() && isbh.time[h] <= isbd.time[r] {
            // A corrupt (NaN, negative, fractional) burst number is no burst, not burst 0.
            if let Some(id) = burst_id(n[h]) {
                match header(h) {
                    Some(hd) => current.insert(id, hd),
                    None => current.remove(&id),
                };
            }
            h += 1;
        }
        let Some(hd) = burst_id(dn[r]).and_then(|id| current.get(&id)) else { continue };
        let (Some(x), Some(y), Some(z)) = (row(xs, r), row(ys, r), row(zs, r)) else { continue };
        let (t, axes) = out.entry((hd.gyro, hd.instance)).or_default();
        // A corrupt row number can't overflow the sample index: it just has no samples.
        let Some(first) =
            (seq[r].is_finite() && seq[r] >= 0.0).then(|| (seq[r] as usize).checked_mul(PER_ROW)).flatten()
        else {
            continue;
        };
        for k in 0..PER_ROW {
            let Some(i) = first.checked_add(k).filter(|&i| i < hd.count) else { break };
            t.push(hd.start + i as f64 / hd.rate);
            for (a, v) in axes.iter_mut().zip([x[k], y[k], z[k]]) {
                a.push(v as f64 / hd.mul);
            }
        }
    }
    let mut tables: Vec<MsgTable> = out
        .into_iter()
        .map(|((gyro, instance), (time, axes))| {
            let (base, fields, unit) = if gyro {
                ("ISBG", ["GyrX", "GyrY", "GyrZ"], "rad/s")
            } else {
                ("ISBA", ["AccX", "AccY", "AccZ"], "m/s/s")
            };
            let mut t = MsgTable {
                name: format!("{base}[{instance}]"),
                base: base.into(),
                instance: Some(instance as i64),
                fields: fields
                    .iter()
                    .map(|f| FieldMeta { name: f.to_string(), unit: Some(unit.into()), mult: None, kind: 'f' })
                    .collect(),
                columns: axes.into_iter().map(Column::Num).collect(),
                time,
            };
            t.sort_by_time();
            t
        })
        .collect();
    tables.sort_by(|a, b| a.name.cmp(&b.name));
    tables
}

fn array<'a>(t: &'a MsgTable, name: &str) -> Option<&'a [f32]> {
    match t.columns.get(t.field_index(name)?)?.resolved() {
        Column::Array { data, width: PER_ROW } => Some(data),
        _ => None,
    }
}

fn row(data: &[f32], r: usize) -> Option<&[f32]> {
    data.get(r * PER_ROW..(r + 1) * PER_ROW)
}

/// An ISBH/ISBD burst number: a whole number in `u32`'s range.
fn burst_id(x: f64) -> Option<u32> {
    (x >= 0.0 && x <= u32::MAX as f64 && x.fract() == 0.0).then_some(x as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, fields: &[(&str, Column)], time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: fields.iter().map(|(n, _)| FieldMeta { name: n.to_string(), ..Default::default() }).collect(),
            columns: fields.iter().map(|(_, c)| c.clone()).collect(),
            time,
        }
    }

    #[test]
    fn before_or_after_filtering_from_the_logging_options() {
        use crate::{LogFormat, Param};
        use FilterStage::{After, Before};
        let log = |imus: usize, params: &[(&str, f64)]| {
            let mut l = Log::new(LogFormat::DataFlashBin);
            for i in 0..imus {
                l.messages.insert(format!("IMU[{i}]"), MsgTable { base: "IMU".into(), ..Default::default() });
            }
            for (n, v) in params {
                l.params
                    .insert(n.to_string(), Param { name: n.to_string(), value: *v, default: None, history: vec![] });
            }
            l
        };
        // Nothing set: samples are from before filtering.
        assert_eq!(log(2, &[]).imu_sample_source("ISBG", 1), (1, Before));
        assert_eq!(log(2, &[]).imu_sample_source("GYR", 0), (0, Before));
        // Raw IMU logging, before and after (bit 3), two IMUs: 2 and 3 are after.
        let raw = log(2, &[("INS_RAW_LOG_OPT", 8.0)]);
        assert_eq!(raw.imu_sample_source("GYR", 1), (1, Before));
        assert_eq!(raw.imu_sample_source("GYR", 3), (1, After));
        assert_eq!(log(2, &[("INS_RAW_LOG_OPT", 4.0)]).imu_sample_source("GYR", 1), (1, After), "after only");
        // Batch sampler: after only (bit 1), and before and after (bit 2).
        assert_eq!(log(1, &[("INS_LOG_BAT_OPT", 2.0)]).imu_sample_source("ISBG", 0), (0, After));
        let both = log(1, &[("INS_LOG_BAT_OPT", 4.0)]);
        assert_eq!((both.imu_sample_source("ISBG", 0), both.imu_sample_source("ISBG", 1)), ((0, Before), (0, After)));
        // After filtering at the sensor rate alternates with before.
        assert_eq!(log(1, &[("INS_LOG_BAT_OPT", 3.0)]).imu_sample_source("ISBG", 0), (0, Before));
        // ... but samples at the sensor rate, faster than the 2 kHz filters, are unfiltered
        // whatever their number says; at the filter rate they are what they say.
        let sensor_rate = |hz: f64| {
            let mut l = log(1, &[("INS_LOG_BAT_OPT", 5.0), ("INS_GYRO_RATE", 1.0)]);
            let time = (0..100).map(|k| k as f64 / hz).collect();
            l.messages.insert("ISBG[1]".into(), MsgTable { base: "ISBG".into(), time, ..Default::default() });
            l.imu_sample_source("ISBG", 1)
        };
        assert_eq!(sensor_rate(8000.0), (0, Before));
        assert_eq!(sensor_rate(2000.0), (0, After));
    }

    #[test]
    fn bursts_become_evenly_timed_samples() {
        let num = |v: &[f64]| Column::Num(v.to_vec());
        // Burst 0: gyro 0, 40 samples at 1 kHz from 10 s, scaled by 100. Burst 1: accel 1,
        // with a header whose rate is broken (its data is dropped).
        let isbh = table(
            "ISBH",
            &[
                ("N", num(&[0.0, 1.0])),
                ("type", num(&[1.0, 0.0])),
                ("instance", num(&[0.0, 1.0])),
                ("mul", num(&[100.0, 10.0])),
                ("smp_cnt", num(&[40.0, 40.0])),
                ("SampleUS", num(&[10_000_000.0, 20_000_000.0])),
                ("smp_rate", num(&[1000.0, 0.0])),
            ],
            vec![10.5, 20.5],
        );
        let ramp = |base: f64| (0..PER_ROW).map(|k| base + k as f64).collect::<Vec<_>>();
        let arr = |rows: &[Vec<f64>]| Column::Array {
            data: rows.concat().iter().map(|&x| x as f32).collect(),
            width: PER_ROW,
        };
        let isbd = table(
            "ISBD",
            &[
                ("N", num(&[0.0, 0.0, 1.0, 7.0])),
                ("seqno", num(&[0.0, 1.0, 0.0, 0.0])),
                ("x", arr(&[ramp(0.0), ramp(32.0), ramp(0.0), ramp(0.0)])),
                ("y", arr(&[ramp(100.0), ramp(132.0), ramp(0.0), ramp(0.0)])),
                ("z", arr(&[ramp(-50.0), ramp(-18.0), ramp(0.0), ramp(0.0)])),
            ],
            vec![10.6, 10.7, 20.6, 20.7],
        );
        let t = tables(&isbh, &isbd);
        assert_eq!(t.len(), 1, "the broken header's burst and the unknown one are left out");
        let g = &t[0];
        assert_eq!((g.name.as_str(), g.base.as_str(), g.instance), ("ISBG[0]", "ISBG", Some(0)));
        assert_eq!(g.len(), 40, "the second row stops at the sample count");
        assert_eq!(g.time[0], 10.0);
        assert!((g.time[39] - 10.039).abs() < 1e-12);
        let x = g.num("GyrX").unwrap();
        assert_eq!((x[0], x[33], x[39]), (0.0, 0.33, 0.39));
        assert_eq!(g.num("GyrY").as_deref().unwrap()[1], 1.01);
        assert_eq!(g.fields[2].unit.as_deref(), Some("rad/s"));

        // A corrupt row number and a header without a start time add nothing, and don't panic.
        let mut bad = isbd.clone();
        if let Column::Num(seq) = &mut bad.columns[1] {
            seq[1] = f64::MAX;
        }
        assert_eq!(tables(&isbh, &bad)[0].len(), 32);
        let mut no_start = isbh.clone();
        if let Column::Num(s) = &mut no_start.columns[5] {
            s[0] = f64::NAN;
        }
        assert!(tables(&no_start, &isbd).is_empty());

        // A NaN or negative burst number is no burst; `as u32` made both burst 0, so these
        // rows' samples landed in burst 0's.
        let mut nan_n = isbd.clone();
        if let Column::Num(n) = &mut nan_n.columns[0] {
            n[2] = f64::NAN;
            n[3] = -1.0;
        }
        if let Column::Array { data, .. } = &mut nan_n.columns[2] {
            data[2 * PER_ROW..].fill(999.0);
        }
        let t = tables(&isbh, &nan_n);
        assert_eq!((t.len(), t[0].len()), (1, 40));
        assert!(t[0].num("GyrX").as_deref().unwrap().iter().all(|&x| x < 9.0), "no 999s from the corrupt rows");
        assert_eq!((burst_id(3.0), burst_id(-1.0), burst_id(f64::NAN), burst_id(0.5)), (Some(3), None, None, None));
    }
}
