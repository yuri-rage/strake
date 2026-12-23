//! Tables whose columns are decoded from the log's bytes the first time they are read.
//!
//! Opening a binary log decodes only each record's time (and, for a message with
//! instances, its instance); a field's values are decoded when something reads them, from
//! the file's bytes, which the log keeps, and its table's record offsets.

use crate::index::Seg;
use crate::{decode_num, decode_str, f32_exact, is_str, rd, type_size, Fmt, PAR_COLUMNS_ROWS};
use logcore::{Column, ColumnSource, FieldMeta, MsgTable};
use rayon::prelude::*;
use std::sync::Arc;

/// A log file's bytes, shared by every table read from them.
pub(crate) type Bytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// Record body offsets, 4 bytes each: offsets in file order ascend, so past 4 GiB only
/// where each 4 GiB block starts is kept besides. (Out of order and past 4 GiB, which only a
/// table sorted by time can be, they are 8 bytes each.)
#[derive(Debug, PartialEq)]
pub(crate) enum Offsets {
    Packed {
        /// Each offset's low 32 bits.
        lo: Vec<u32>,
        /// For each 4 GiB block past the first, the first row in it or past it: row `i` is
        /// in block `starts.partition_point(|&s| s <= i)`.
        starts: Vec<usize>,
    },
    Wide(Vec<u64>),
}

impl Offsets {
    /// `rows` offsets.
    pub(crate) fn build(offs: impl Iterator<Item = usize> + Clone, rows: usize) -> Offsets {
        let mut lo = Vec::with_capacity(rows);
        let mut starts = Vec::new();
        for (i, o) in offs.clone().enumerate() {
            let block = ((o as u64) >> 32) as usize;
            if block < starts.len() {
                return Offsets::Wide(offs.map(|o| o as u64).collect());
            }
            while starts.len() < block {
                starts.push(i);
            }
            lo.push(o as u32);
        }
        Offsets::Packed { lo, starts }
    }

    /// The records of `segs`, one after another: their offsets, and their times. Each
    /// segment is freed once copied.
    pub(crate) fn join(segs: Vec<Seg>) -> (Offsets, Vec<f64>) {
        let rows = segs.iter().map(Seg::len).sum();
        let offs = Offsets::build(segs.iter().flat_map(|s| s.offs.iter().copied()), rows);
        let mut times = Vec::with_capacity(rows);
        for s in segs {
            times.extend_from_slice(&s.times);
        }
        (offs, times)
    }

    pub(crate) fn len(&self) -> usize {
        match self {
            Offsets::Packed { lo, .. } => lo.len(),
            Offsets::Wide(v) => v.len(),
        }
    }

    #[inline]
    pub(crate) fn get(&self, i: usize) -> usize {
        match self {
            Offsets::Packed { lo, starts } if starts.is_empty() => lo[i] as usize,
            Offsets::Packed { lo, starts } => {
                (lo[i] as u64 | (starts.partition_point(|&s| s <= i) as u64) << 32) as usize
            }
            Offsets::Wide(v) => v[i] as usize,
        }
    }

    fn take(&self, idx: &[usize]) -> Offsets {
        Offsets::build(idx.iter().map(|&i| self.get(i)), idx.len())
    }

    /// Add an offset no smaller than any before it (records in file order).
    pub(crate) fn push_ascending(&mut self, o: usize) {
        match self {
            Offsets::Packed { lo, starts } => {
                let block = ((o as u64) >> 32) as usize;
                while starts.len() < block {
                    starts.push(lo.len());
                }
                lo.push(o as u32);
            }
            Offsets::Wide(v) => v.push(o as u64),
        }
    }

    /// Every offset, in order, without a search per row.
    pub(crate) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        let (lo, starts, wide): (&[u32], &[usize], &[u64]) = match self {
            Offsets::Packed { lo, starts } => (lo, starts, &[]),
            Offsets::Wide(v) => (&[], &[], v),
        };
        let mut block = 0;
        let packed = lo.iter().enumerate().map(move |(i, &l)| {
            while block < starts.len() && starts[block] <= i {
                block += 1;
            }
            (l as u64 | (block as u64) << 32) as usize
        });
        packed.chain(wide.iter().map(|&o| o as usize))
    }
}

/// One table's columns: the file, the format and the table's records.
pub(crate) struct TableSource {
    data: Bytes,
    fmt: Arc<Fmt>,
    offs: Offsets,
}

impl ColumnSource for TableSource {
    fn decode(&self, field: usize) -> Column {
        let data: &[u8] = (*self.data).as_ref();
        let offs = &self.offs;
        decode_column(data, &self.fmt, field, offs.len(), |i| offs.get(i))
    }

    fn take(&self, idx: &[usize]) -> Arc<dyn ColumnSource> {
        Arc::new(TableSource { data: self.data.clone(), fmt: self.fmt.clone(), offs: self.offs.take(idx) })
    }
}

/// Field `field` of `rows` records, record `i`'s body at `off(i)` in `data`. A large table's
/// rows are decoded in parallel (a raw IMU log's GYR is most of the log).
pub(crate) fn decode_column(
    data: &[u8],
    fmt: &Fmt,
    field: usize,
    rows: usize,
    off: impl Fn(usize) -> usize + Sync,
) -> Column {
    let (c, fo) = (fmt.format[field], fmt.offsets[field]);
    let par = rows > PAR_COLUMNS_ROWS;
    fn collect<T: Send>(rows: usize, par: bool, f: impl Fn(usize) -> T + Sync + Send) -> Vec<T> {
        if par {
            (0..rows).into_par_iter().map(f).collect()
        } else {
            (0..rows).map(f).collect()
        }
    }
    if is_str(c) {
        let sz = type_size(c).unwrap();
        Column::Str(collect(rows, par, |i| {
            let o = off(i) + fo;
            decode_str(&data[o..o + sz])
        }))
    } else if c == 'a' {
        let mut v = vec![0f32; rows * 32];
        let fill = |(i, row): (usize, &mut [f32])| {
            let o = off(i) + fo;
            for (k, x) in row.iter_mut().enumerate() {
                *x = i16::from_le_bytes(rd(data, o + 2 * k)) as f32;
            }
        };
        if par {
            v.par_chunks_mut(32).enumerate().for_each(fill);
        } else {
            v.chunks_mut(32).enumerate().for_each(fill);
        }
        Column::Array { data: v, width: 32 }
    } else if f32_exact(c) {
        // Exact in an f32: half the memory of an f64.
        Column::F32(collect(rows, par, |i| decode_num(c, data, off(i) + fo) as f32))
    } else {
        Column::Num(collect(rows, par, |i| decode_num(c, data, off(i) + fo)))
    }
}

/// A table of the records at `offs` in `data`, at `time`, with every column lazy.
pub(crate) fn lazy_table(
    data: &Bytes,
    fmt: &Arc<Fmt>,
    fields: Vec<FieldMeta>,
    offs: Offsets,
    time: Vec<f64>,
) -> MsgTable {
    let rows = offs.len();
    let source: Arc<dyn ColumnSource> = Arc::new(TableSource { data: data.clone(), fmt: fmt.clone(), offs });
    let columns = fmt
        .format
        .iter()
        .enumerate()
        .map(|(i, &c)| Column::lazy(source.clone(), i, rows, !is_str(c) && c != 'a'))
        .collect();
    MsgTable { name: fmt.name.clone(), base: fmt.name.clone(), instance: None, fields, columns, time }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Offsets past 4 GiB, in file order, keep 4 bytes each; out of order they are kept
    /// whole. Either way each reads back as it was.
    #[test]
    fn offsets_past_4_gib() {
        const G4: usize = 1 << 32;
        // Blocks 0, 1 and 3 (none in block 2), then sorted out of order.
        let offs = [7, G4 - 1, G4, G4 + 9, 3 * G4 + 5, 3 * G4 + 6];
        let o = Offsets::build(offs.iter().copied(), offs.len());
        assert!(matches!(&o, Offsets::Packed { starts, .. } if starts == &[2, 4, 4]));
        assert_eq!((0..offs.len()).map(|i| o.get(i)).collect::<Vec<_>>(), offs);
        let back = o.take(&[4, 0, 2]);
        assert!(matches!(back, Offsets::Wide(_)));
        assert_eq!((0..3).map(|i| back.get(i)).collect::<Vec<_>>(), [3 * G4 + 5, 7, G4]);
        // Reordered rows below 4 GiB stay 4 bytes.
        let small = Offsets::build([30, 10, 20].into_iter(), 3).take(&[2, 0]);
        assert_eq!(small, Offsets::Packed { lo: vec![20, 30], starts: vec![] });
        // Joined segments.
        let segs =
            vec![Seg { offs: vec![1, G4 + 1], times: vec![0.5, 1.5] }, Seg { offs: vec![G4 + 2], times: vec![2.5] }];
        // Pushed in file order and read back in order: the same as built.
        let mut pushed = Offsets::Packed { lo: Vec::new(), starts: Vec::new() };
        let asc = [7, G4 - 1, G4, G4 + 9, 3 * G4 + 5, 3 * G4 + 6];
        asc.iter().for_each(|&x| pushed.push_ascending(x));
        assert_eq!(pushed, Offsets::build(asc.iter().copied(), asc.len()));
        assert_eq!(pushed.iter().collect::<Vec<_>>(), asc);
        let (o, t) = Offsets::join(segs);
        assert_eq!((o.get(0), o.get(1), o.get(2), t), (1, G4 + 1, G4 + 2, vec![0.5, 1.5, 2.5]));
    }
}
