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

/// Record body offsets: 4 bytes each in a file below 4 GiB, 8 past it.
pub(crate) enum Offsets {
    U32(Vec<u32>),
    U64(Vec<u64>),
}

impl Offsets {
    /// The records of `segs`, one after another, in a file of `len` bytes: their offsets,
    /// and their times. Each segment is freed once copied.
    pub(crate) fn join(segs: Vec<Seg>, len: usize) -> (Offsets, Vec<f64>) {
        let rows = segs.iter().map(Seg::len).sum();
        let mut times = Vec::with_capacity(rows);
        let offs = if u32::try_from(len).is_ok() {
            let mut v = Vec::with_capacity(rows);
            for s in segs {
                v.extend(s.offs.iter().map(|&o| o as u32));
                times.extend_from_slice(&s.times);
            }
            Offsets::U32(v)
        } else {
            let mut v = Vec::with_capacity(rows);
            for s in segs {
                v.extend(s.offs.iter().map(|&o| o as u64));
                times.extend_from_slice(&s.times);
            }
            Offsets::U64(v)
        };
        (offs, times)
    }

    fn len(&self) -> usize {
        match self {
            Offsets::U32(v) => v.len(),
            Offsets::U64(v) => v.len(),
        }
    }

    #[inline]
    fn get(&self, i: usize) -> usize {
        match self {
            Offsets::U32(v) => v[i] as usize,
            Offsets::U64(v) => v[i] as usize,
        }
    }

    fn take(&self, idx: &[usize]) -> Offsets {
        match self {
            Offsets::U32(v) => Offsets::U32(idx.iter().map(|&i| v[i]).collect()),
            Offsets::U64(v) => Offsets::U64(idx.iter().map(|&i| v[i]).collect()),
        }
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
