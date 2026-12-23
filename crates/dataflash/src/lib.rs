//! ArduPilot DataFlash log parser (.bin and text .log).
//!
//! Binary parsing is two-pass: a scan indexes every record by message id (and learns
//! FMT/FMTU/UNIT/MULT on the way), on every core for a large file, then every message
//! type is decoded in parallel straight into columnar storage.

mod convert;
mod index;
mod slice;
mod text;

use logcore::{Column, FieldMeta, Log, LogFormat, MsgTable};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::Path;

pub use convert::{anonymize, bin_to_text, random_origin, text_to_bin, AnonymizeReport};
pub use slice::{slice, SliceReport};
pub use text::parse_text;

const HEAD1: u8 = 0xA3;
const HEAD2: u8 = 0x95;
const FMT_ID: u8 = 128;
const FMT_LEN: usize = 89;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a DataFlash log: {0}")]
    Format(String),
}

/// Size in bytes of a DataFlash format char.
pub fn type_size(c: char) -> Option<usize> {
    Some(match c {
        'b' | 'B' | 'M' => 1,
        'h' | 'H' | 'c' | 'C' | 'g' => 2,
        'i' | 'I' | 'f' | 'e' | 'E' | 'L' | 'n' => 4,
        'd' | 'q' | 'Q' => 8,
        'N' => 16,
        'Z' | 'a' => 64,
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fmt {
    pub id: u8,
    pub len: usize,
    pub name: String,
    pub format: Vec<char>,
    pub columns: Vec<String>,
    /// Byte offset of each field within the record body (after the 3-byte header).
    pub offsets: Vec<usize>,
    /// Index of the timestamp field and its scale to seconds.
    pub time_field: Option<(usize, f64)>,
}

impl Fmt {
    pub(crate) fn new(id: u8, len: usize, name: &str, format: &str, columns: &str) -> Option<Fmt> {
        let format: Vec<char> = format.chars().collect();
        let columns: Vec<String> = columns.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        let mut offsets = Vec::with_capacity(format.len());
        let mut off = 0;
        for &c in &format {
            offsets.push(off);
            off += type_size(c)?;
        }
        if columns.len() != format.len() {
            return None;
        }
        // A timestamp must be a number: a corrupt FMT naming a string or array "TimeUS"
        // leaves the message without one.
        let numeric = |i: &usize| !matches!(format[*i], 'n' | 'N' | 'Z' | 'a');
        // Raw IMU samples (GYR, ACC) are written in bursts as the sensor's buffer is read,
        // so their TimeUS bunches up; SampleUS is when each was measured, evenly spaced, as
        // a spectrum needs.
        let raw_imu = matches!(name, "GYR" | "ACC");
        let sample_us = columns.iter().position(|c| c == "SampleUS").filter(|_| raw_imu).filter(numeric);
        let time_field = sample_us
            .map(|i| (i, 1e-6))
            .or_else(|| columns.iter().position(|c| c == "TimeUS").filter(numeric).map(|i| (i, 1e-6)))
            .or_else(|| columns.iter().position(|c| c == "TimeMS").filter(numeric).map(|i| (i, 1e-3)));
        Some(Fmt { id, len, name: name.to_string(), format, columns, offsets, time_field })
    }

    /// Length of the record body implied by the format string.
    pub fn body_len(&self) -> usize {
        self.format.iter().map(|&c| type_size(c).unwrap_or(0)).sum()
    }
}

#[inline]
fn rd<const N: usize>(b: &[u8], o: usize) -> [u8; N] {
    b[o..o + N].try_into().unwrap()
}

/// Decode a numeric field at `o` in `b` (record body), applying DataFlash scaling.
#[inline]
fn decode_num(c: char, b: &[u8], o: usize) -> f64 {
    match c {
        'b' => b[o] as i8 as f64,
        'B' | 'M' => b[o] as f64,
        'h' => i16::from_le_bytes(rd(b, o)) as f64,
        'H' => u16::from_le_bytes(rd(b, o)) as f64,
        'c' => i16::from_le_bytes(rd(b, o)) as f64 * 0.01,
        'C' => u16::from_le_bytes(rd(b, o)) as f64 * 0.01,
        'g' => half::f16::from_le_bytes(rd(b, o)).to_f64(),
        'i' => i32::from_le_bytes(rd(b, o)) as f64,
        'I' => u32::from_le_bytes(rd(b, o)) as f64,
        'e' => i32::from_le_bytes(rd(b, o)) as f64 * 0.01,
        'E' => u32::from_le_bytes(rd(b, o)) as f64 * 0.01,
        'L' => i32::from_le_bytes(rd(b, o)) as f64 * 1e-7,
        'f' => f32::from_le_bytes(rd(b, o)) as f64,
        'd' => f64::from_le_bytes(rd(b, o)),
        'q' => i64::from_le_bytes(rd(b, o)) as f64,
        'Q' => u64::from_le_bytes(rd(b, o)) as f64,
        _ => f64::NAN,
    }
}

/// Format types whose every value an f32 holds exactly: floats logged as f32 or f16, and
/// integers of 16 bits or fewer. (Scaled types, such as `c`'s hundredths, are not.)
fn f32_exact(c: char) -> bool {
    matches!(c, 'f' | 'g' | 'b' | 'B' | 'M' | 'h' | 'H')
}

fn decode_str(b: &[u8]) -> String {
    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim_end().to_string()
}

fn is_str(c: char) -> bool {
    matches!(c, 'n' | 'N' | 'Z')
}

/// Units/multipliers learned from FMTU/UNIT/MULT.
#[derive(Default)]
pub(crate) struct Meta {
    pub units: HashMap<char, String>,
    pub mults: HashMap<char, f64>,
    /// fmt id -> (unit ids, mult ids)
    pub fmtu: HashMap<u8, (String, String)>,
}

impl Meta {
    pub(crate) fn field_meta(&self, fmt: &Fmt) -> (Vec<FieldMeta>, Option<usize>) {
        let (uids, mids) = self.fmtu.get(&fmt.id).cloned().unwrap_or_default();
        let uids: Vec<char> = uids.chars().collect();
        let mids: Vec<char> = mids.chars().collect();
        let mut inst = None;
        let fields = fmt
            .columns
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let u = uids.get(i).copied();
                if u == Some('#') && inst.is_none() {
                    inst = Some(i);
                }
                let unit = u.and_then(|u| self.units.get(&u)).filter(|s| !s.is_empty()).cloned();
                let mult = mids.get(i).and_then(|m| self.mults.get(m)).copied().filter(|m| *m != 0.0 && *m != 1.0);
                FieldMeta { name: name.clone(), unit, mult, kind: fmt.format[i] }
            })
            .collect();
        (fields, inst)
    }
}

/// Parse a DataFlash .bin or text .log file, detecting the format from its contents.
pub fn parse_file(path: &Path) -> Result<Log, Error> {
    parse_file_filtered(path, |_| true)
}

/// Parse a DataFlash .bin or text .log file, decoding only binary message types for which
/// `keep(name)` returns `true` (timestamps are still scanned to preserve `duration()`).
/// Text `.log` files are parsed in full.
pub fn parse_file_filtered<F: Fn(&str) -> bool>(path: &Path, keep: F) -> Result<Log, Error> {
    // Read, not memory-mapped: a mapped file cut short while open (an SD card pulled, a
    // log still being copied) crashes the process instead of failing the read.
    let data = read_file(path)?;
    let size = data.len() as u64;
    if data.is_empty() {
        return Err(Error::Format("empty file".into()));
    }
    let binary = data.len() >= 2 && data[0] == HEAD1 && data[1] == HEAD2;
    // Binary logs: the file is let go once its records are decoded, before the derived
    // tables (batch samples, sorting) need memory of their own.
    let mut log = if binary || !looks_like_text(&data) {
        let d = decode_bin(&data, keep)?;
        let_go(data);
        d.finish()
    } else {
        // A text log, most likely; if not, the binary parser may still find records.
        match parse_text(&data) {
            Ok(log) => log,
            Err(e) => {
                let d = decode_bin(&data, keep).map_err(|_| e)?;
                let_go(data);
                d.finish()
            }
        }
    };
    log.path = Some(path.to_path_buf());
    log.file_size = size;
    Ok(log)
}

/// Free a file's bytes: on a thread of its own for a large file, since handing gigabytes
/// back to the system takes a tenth of a second or more.
fn let_go(data: Vec<u8>) {
    if data.len() >= PAR_READ_MIN {
        std::thread::spawn(move || drop(data));
    }
}

/// Files below this are read on one thread.
const PAR_READ_MIN: usize = 16 << 20;
/// The part of a file each thread reads at a time.
const READ_CHUNK: usize = 8 << 20;

/// Read a whole file, as `std::fs::read` does, on several threads at once for a large one
/// (one thread copies from the system's file cache at about 2 GB/s).
fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(any(unix, windows))]
    {
        let len = std::fs::metadata(path)?.len();
        if len >= PAR_READ_MIN as u64 && rayon::current_num_threads() > 1 {
            return read_par(path, READ_CHUNK);
        }
    }
    std::fs::read(path)
}

/// [`read_file`] on every core, `chunk` bytes at a time.
#[cfg(any(unix, windows))]
fn read_par(path: &Path, chunk: usize) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek};
    let mut file = std::fs::File::open(path)?;
    let len = usize::try_from(file.metadata()?.len()).map_err(std::io::Error::other)?;
    let mut buf = vec![0u8; len];
    let got = buf
        .par_chunks_mut(chunk)
        .enumerate()
        .map(|(i, part)| read_at(&file, part, (i * chunk) as u64))
        .collect::<std::io::Result<Vec<usize>>>()?;
    // A file cut short while it was read ends at the first part that came up short.
    let mut end = 0;
    for g in got {
        end += g;
        if g < chunk {
            break;
        }
    }
    buf.truncate(end);
    // And one that grew goes on to its new end.
    if end == len {
        file.seek(std::io::SeekFrom::Start(len as u64))?;
        file.read_to_end(&mut buf)?;
    }
    Ok(buf)
}

/// Fill `buf` from `file` at `offset`, short only at the end of the file. Returns the bytes
/// read.
#[cfg(any(unix, windows))]
fn read_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    #[cfg(unix)]
    use std::os::unix::fs::FileExt;
    #[cfg(windows)]
    use std::os::windows::fs::FileExt;
    let mut done = 0;
    while done < buf.len() {
        let pos = offset + done as u64;
        #[cfg(unix)]
        let r = file.read_at(&mut buf[done..], pos);
        #[cfg(windows)]
        let r = file.seek_read(&mut buf[done..], pos);
        match r {
            Ok(0) => break,
            Ok(k) => done += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

/// Whether a file starts like text: no control bytes but tab, CR and LF (NUL padding
/// or record headers mean binary). Non-ASCII bytes are allowed, for UTF-8 messages.
fn looks_like_text(data: &[u8]) -> bool {
    data.starts_with(b"FMT")
        || data.iter().take(4096).all(|&b| !(b < 0x20 || b == 0x7f) || matches!(b, b'\t' | b'\r' | b'\n'))
}

/// Result of indexing a binary log: formats, units and every record in file order.
pub struct Scan {
    /// Format per message id.
    pub fmts: Vec<Option<Fmt>>,
    pub(crate) meta: Meta,
    /// (offset of the 0xA3 header byte, message id) for every valid record.
    pub records: Vec<(usize, u8)>,
    /// Bytes that were not part of any valid record.
    pub skipped: usize,
}

/// Index a binary DataFlash log in one sequential pass, resynchronizing on corrupt bytes.
pub fn scan(data: &[u8]) -> Scan {
    let mut records = Vec::with_capacity(data.len() / 40);
    let (fmts, meta, skipped) = scan_with(data, |pos, id, _| records.push((pos, id)));
    Scan { fmts, meta, records, skipped }
}

/// [`scan`]'s pass, calling `on_record(offset, id, format)` for every valid record in file
/// order instead of collecting them. A type's format is final when its first record is
/// seen: the first definition stands.
fn scan_with(data: &[u8], mut on_record: impl FnMut(usize, u8, &Fmt)) -> (Vec<Option<Fmt>>, Meta, usize) {
    let mut fmts: Vec<Option<Fmt>> = vec![None; 256];
    fmts[FMT_ID as usize] = fmt_fmt();
    let mut meta = Meta::default();
    let mut skipped = 0usize;
    let mut pos = 0usize;
    let n = data.len();
    while pos + 3 <= n {
        if data[pos] != HEAD1 || data[pos + 1] != HEAD2 {
            pos += 1;
            skipped += 1;
            continue;
        }
        let id = data[pos + 2];
        let Some(fmt) = &fmts[id as usize] else {
            pos += 1;
            skipped += 1;
            continue;
        };
        let len = fmt.len;
        if pos + len > n {
            skipped += n - pos;
            break;
        }
        let body = &data[pos + 3..pos + len];
        if id == FMT_ID {
            learn_fmt(&mut fmts, body);
        } else {
            read_meta(&mut meta, fmt, body);
        }
        on_record(pos, id, fmts[id as usize].as_ref().unwrap());
        pos += len;
    }
    (fmts, meta, skipped)
}

/// FMT's own format, which every log starts out knowing.
fn fmt_fmt() -> Option<Fmt> {
    Fmt::new(FMT_ID, FMT_LEN, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns")
}

/// Learn the format an FMT record's `body` defines, unless its type already has one: the
/// first definition stands. Records already indexed were read with it, and later readers
/// look a record's format up by type, so a different redefinition (or one of FMT itself)
/// would make them misread or overrun it. Returns the type it defined.
fn learn_fmt(fmts: &mut [Option<Fmt>], body: &[u8]) -> Option<u8> {
    let t = body[0];
    let l = body[1] as usize;
    if t == FMT_ID || fmts[t as usize].is_some() {
        return None;
    }
    let f = Fmt::new(t, l, &decode_str(&body[2..6]), &decode_str(&body[6..22]), &decode_str(&body[22..86]))?;
    (f.body_len() + 3 == l).then(|| fmts[t as usize] = Some(f)).map(|_| t)
}

/// Learn units, multipliers or a type's unit and multiplier ids from a UNIT, MULT or FMTU
/// record (`body`, of format `fmt`); other records are ignored.
fn read_meta(meta: &mut Meta, fmt: &Fmt, body: &[u8]) {
    // Field `i`'s bytes, by its own type's size (the definition's fields need not be the
    // standard ones, nor in the standard order).
    let field = |i: usize| {
        let o = fmt.offsets[i];
        &body[o..(o + type_size(fmt.format[i]).unwrap_or(0)).min(body.len())]
    };
    match fmt.name.as_str() {
        "UNIT" if fmt.format.len() >= 3 => {
            let c = body[fmt.offsets[1]] as char;
            meta.units.insert(c, decode_str(field(2)));
        }
        "MULT" if fmt.format.len() >= 3 => {
            let c = body[fmt.offsets[1]] as char;
            meta.mults.insert(c, decode_num(fmt.format[2], body, fmt.offsets[2]));
        }
        "FMTU" if fmt.format.len() >= 4 => {
            let t = body[fmt.offsets[1]];
            let (u, m) = (decode_str(field(2)), decode_str(field(3)));
            meta.fmtu.insert(t, (u, m));
        }
        _ => {}
    }
}

impl Scan {
    /// Unit label of a field from FMTU/UNIT, if logged.
    pub fn unit(&self, fmt: &Fmt, field: usize) -> Option<String> {
        let (u, _) = self.meta.fmtu.get(&fmt.id)?;
        let c = u.chars().nth(field)?;
        self.meta.units.get(&c).cloned()
    }

    /// Multiplier of a field from FMTU/MULT, if logged.
    pub fn mult(&self, fmt: &Fmt, field: usize) -> Option<f64> {
        let (_, m) = self.meta.fmtu.get(&fmt.id)?;
        let c = m.chars().nth(field)?;
        self.meta.mults.get(&c).copied()
    }
}

/// Parse an in-memory DataFlash binary log.
pub fn parse_bin(data: &[u8]) -> Result<Log, Error> {
    parse_bin_filtered(data, |_| true)
}

/// Parse an in-memory DataFlash binary log, decoding only message types for which
/// `keep(name)` returns `true`. Timestamps of all records are still tracked so
/// `log.t_min`, `log.t_max`, and `log.duration()` match a full parse.
pub fn parse_bin_filtered<F: Fn(&str) -> bool>(data: &[u8], keep: F) -> Result<Log, Error> {
    Ok(decode_bin(data, keep)?.finish())
}

/// A binary log's tables, decoded but not yet derived from: all that needs the file's bytes.
struct Decoded {
    log: Log,
    span: logcore::TimeSpan,
}

impl Decoded {
    /// Modes, events, parameters and the rest derived from the tables, and the time range.
    fn finish(self) -> Log {
        let Decoded { mut log, span } = self;
        // Derivation sorts the tables first (and `finalize` checks again, for those it adds).
        log.derive_from_dataflash_tables();
        log.finalize();
        if let Some((min_t, max_t, _)) = span.range() {
            if log.t_min == 0.0 && log.t_max == 0.0 {
                log.t_min = min_t;
                log.t_max = max_t;
            } else {
                log.t_min = log.t_min.min(min_t);
                log.t_max = log.t_max.max(max_t);
            }
        }
        log
    }
}

fn decode_bin<F: Fn(&str) -> bool>(data: &[u8], keep: F) -> Result<Decoded, Error> {
    // Pass 1: each kept type's record offsets, and the times.
    let index::Index { fmts, meta, skipped, offsets, implicit: implicit_times, span, records } =
        index::index(data, keep);
    if records == 0 {
        return Err(Error::Format("no DataFlash records found".into()));
    }

    // Pass 2: decode each kept message type in parallel, each type's offsets freed as soon
    // as it is decoded.
    let tables: Vec<Vec<MsgTable>> = offsets
        .into_par_iter()
        .zip(implicit_times)
        .enumerate()
        .filter(|(id, (offs, _))| !offs.is_empty() && fmts[*id].is_some())
        .map(|(id, (offs, implicit))| {
            let fmt = fmts[id].as_ref().unwrap();
            let (fields, inst) = meta.field_meta(fmt);
            decode_instances(data, fmt, fields, inst, offs, implicit)
        })
        .collect();

    let mut log = Log::new(LogFormat::DataFlashBin);
    for t in tables.into_iter().flatten() {
        log.messages.insert(t.name.clone(), t);
    }
    if skipped > 0 {
        log.warnings.push(format!("{skipped} bytes skipped (corrupt or unknown records)"));
    }
    Ok(Decoded { log, span })
}

/// Rows above which a table's columns are decoded in parallel.
const PAR_COLUMNS_ROWS: usize = 100_000;

fn decode_table(data: &[u8], fmt: &Fmt, fields: Vec<FieldMeta>, offs: &[usize], implicit: &[f64]) -> MsgTable {
    let rows = offs.len();
    let column = |(&c, &fo): (&char, &usize)| {
        if is_str(c) {
            let sz = type_size(c).unwrap();
            Column::Str(offs.iter().map(|&o| decode_str(&data[o + fo..o + fo + sz])).collect())
        } else if c == 'a' {
            let mut v = Vec::with_capacity(rows * 32);
            for &o in offs {
                for k in 0..32 {
                    v.push(i16::from_le_bytes(rd(data, o + fo + 2 * k)) as f32);
                }
            }
            Column::Array { data: v, width: 32 }
        } else if f32_exact(c) {
            // Exact in an f32: half the memory of an f64.
            Column::F32(offs.iter().map(|&o| decode_num(c, data, o + fo) as f32).collect())
        } else {
            Column::Num(offs.iter().map(|&o| decode_num(c, data, o + fo)).collect())
        }
    };
    // A large table's columns in parallel (a raw IMU log's GYR is most of the log).
    let columns: Vec<Column> = if rows > PAR_COLUMNS_ROWS {
        fmt.format.par_iter().zip(&fmt.offsets).map(column).collect()
    } else {
        fmt.format.iter().zip(&fmt.offsets).map(column).collect()
    };
    let time = match fmt.time_field {
        Some((i, scale)) => columns[i].as_num().unwrap().iter().map(|v| v * scale).collect(),
        None => implicit.to_vec(),
    };
    MsgTable { name: fmt.name.clone(), base: fmt.name.clone(), instance: None, fields, columns, time }
}

/// [`decode_table`] then [`split_instances`], with the same result, but the rows split by
/// instance before they are decoded: each instance's table is decoded directly, in
/// parallel, rather than all of them in one table that is then copied apart (a raw IMU
/// log's GYR or ACC is most of the log). `implicit` is empty, or a time for each offset.
fn decode_instances(
    data: &[u8],
    fmt: &Fmt,
    fields: Vec<FieldMeta>,
    inst: Option<usize>,
    offs: Vec<usize>,
    implicit: Vec<f64>,
) -> Vec<MsgTable> {
    assert!(implicit.is_empty() || implicit.len() == offs.len());
    // No instance field, or one that `split_instances` leaves whole (not numeric).
    let Some(fi) = inst.filter(|&fi| fi < fmt.format.len() && !is_str(fmt.format[fi]) && fmt.format[fi] != 'a') else {
        return vec![decode_table(data, fmt, fields, &offs, &implicit)];
    };
    // The instance as `split_instances` reads it: the field's value as an integer. (A
    // column decoded as f32 holds these types' values exactly, so this is its value.)
    let (c, fo) = (fmt.format[fi], fmt.offsets[fi]);
    let key = |o: usize| decode_num(c, data, o + fo) as i64;
    let Some(k0) = offs.first().map(|&o| key(o)) else {
        return vec![decode_table(data, fmt, fields, &offs, &implicit)];
    };
    // One instance, the usual case: no grouping at all.
    let Some(split) = offs.iter().position(|&o| key(o) != k0) else {
        let mut table = decode_table(data, fmt, fields, &offs, &implicit);
        table.instance = Some(k0);
        return vec![table];
    };
    // Each instance's offsets (and times), in file order. Rows usually alternate between a
    // few instances (each sensor in turn), so they are found by a scan; by a map only past
    // that (a corrupt log can hold thousands of instance values).
    const SCAN_INSTANCES: usize = 16;
    let head_times = implicit.get(..split).map_or_else(Vec::new, <[f64]>::to_vec);
    let mut groups: Vec<(i64, Vec<usize>, Vec<f64>)> = vec![(k0, offs[..split].to_vec(), head_times)];
    let mut index: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    for (i, &o) in offs.iter().enumerate().skip(split) {
        let k = key(o);
        let found = if groups.len() <= SCAN_INSTANCES {
            groups.iter().position(|g| g.0 == k)
        } else {
            if index.is_empty() {
                index.extend(groups.iter().enumerate().map(|(g, grp)| (grp.0, g)));
            }
            index.get(&k).copied()
        };
        let g = found.unwrap_or_else(|| {
            groups.push((k, Vec::new(), Vec::new()));
            if !index.is_empty() {
                index.insert(k, groups.len() - 1);
            }
            groups.len() - 1
        });
        let g = &mut groups[g];
        g.1.push(o);
        if let Some(&t) = implicit.get(i) {
            g.2.push(t);
        }
    }
    drop((offs, implicit));
    groups.sort_unstable_by_key(|g| g.0);
    groups
        .into_par_iter()
        .map(|(k, o, imp)| {
            let mut t = decode_table(data, fmt, fields.clone(), &o, &imp);
            t.name = format!("{}[{}]", t.base, k);
            t.instance = Some(k);
            t
        })
        .collect()
}

/// Split a table on its instance field into `NAME[i]` tables when more than one instance exists.
pub(crate) fn split_instances(mut table: MsgTable, inst: Option<usize>) -> Vec<MsgTable> {
    let Some(fi) = inst else { return vec![table] };
    let Some(vals) = table.columns.get(fi).and_then(|c| c.as_num()) else { return vec![table] };
    // Rows per instance, in one pass (a corrupt log can hold thousands of instance values).
    let mut rows: std::collections::BTreeMap<i64, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, v) in vals.iter().enumerate().take(table.time.len()) {
        rows.entry(*v as i64).or_default().push(i);
    }
    if rows.len() <= 1 {
        table.instance = rows.keys().next().copied();
        return vec![table];
    }
    rows.into_iter()
        .map(|(k, idx)| {
            let columns = table.columns.iter().map(|c| c.take(&idx)).collect();
            MsgTable {
                name: format!("{}[{}]", table.base, k),
                base: table.base.clone(),
                instance: Some(k),
                fields: table.fields.clone(),
                columns,
                time: idx.iter().map(|&i| table.time[i]).collect(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn rec(id: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![HEAD1, HEAD2, id];
        v.extend_from_slice(body);
        v
    }
    pub(crate) fn fmt_rec(t: u8, len: u8, name: &str, format: &str, cols: &str) -> Vec<u8> {
        let mut b = vec![t, len];
        let mut pad = |s: &str, n: usize| {
            let mut x = s.as_bytes().to_vec();
            x.resize(n, 0);
            b.extend(x);
        };
        pad(name, 4);
        pad(format, 16);
        pad(cols, 64);
        rec(FMT_ID, &b)
    }

    #[test]
    fn parses_synthetic_log() {
        let mut d = Vec::new();
        d.extend(fmt_rec(129, 3 + 8 + 2 + 4 + 1, "TST", "QcLB", "TimeUS,Roll,Lat,I"));
        d.extend(fmt_rec(130, 3 + 8 + 1 + 16 + 16, "FMTU", "QBNN", "TimeUS,FmtType,UnitIds,MultIds"));
        // garbage to test resync
        d.extend([1, 2, 3]);
        for (t, inst) in [(1_000_000u64, 0u8), (2_000_000, 1), (3_000_000, 0)] {
            let mut b = t.to_le_bytes().to_vec();
            b.extend((-1234i16).to_le_bytes());
            b.extend((-353_000_000i32).to_le_bytes());
            b.push(inst);
            d.extend(rec(129, &b));
        }
        let log = parse_bin(&d).unwrap();
        assert!(log.messages.contains_key("TST"));
        let t = &log.messages["TST"];
        assert_eq!(t.len(), 3);
        assert_eq!(t.time, vec![1.0, 2.0, 3.0]);
        assert!((t.num("Roll").as_deref().unwrap()[0] + 12.34).abs() < 1e-9);
        assert!((t.num("Lat").as_deref().unwrap()[0] + 35.3).abs() < 1e-9);
        assert_eq!(log.warnings.len(), 1);
    }

    /// Splitting rows by instance before decoding gives exactly the tables that decoding
    /// them all and then splitting does: with and without a timestamp; for instance values
    /// that are fractional, negative, NaN, out of order, or wider than an f32; for one
    /// instance; for no instance field, or a string one; with an array column; and for a
    /// table large enough for its columns to be decoded in parallel.
    #[test]
    fn instances_split_before_decoding() {
        let le = |v: &[&[u8]]| v.concat();
        // The larger instance alone has more rows than PAR_COLUMNS_ROWS.
        let big = (PAR_COLUMNS_ROWS * 3 / 2 + 7) as u64;
        // Tables expected, format, columns, instance field, and each row's body.
        type Case = (usize, &'static str, &'static str, Option<&'static str>, Vec<Vec<u8>>);
        let cases: Vec<Case> = vec![
            (
                3,
                "Qfh",
                "TimeUS,I,V",
                Some("I"),
                (0..9u64)
                    .map(|r| {
                        le(&[
                            &(r * 1000).to_le_bytes(),
                            &[1.5f32, -2.0, f32::NAN][r as usize % 3].to_le_bytes(),
                            &(r as i16).to_le_bytes(),
                        ])
                    })
                    .collect(),
            ),
            (
                2,
                "fh",
                "I,V",
                Some("I"),
                (0..7u64).map(|r| le(&[&((r % 2) as f32 + 0.25).to_le_bytes(), &(r as i16).to_le_bytes()])).collect(),
            ),
            // Distinct in an f64, not in an f32.
            (
                2,
                "QQh",
                "TimeUS,I,V",
                Some("I"),
                (0..6u64)
                    .map(|r| le(&[&r.to_le_bytes(), &((1u64 << 40) + r % 2).to_le_bytes(), &(r as i16).to_le_bytes()]))
                    .collect(),
            ),
            (
                2,
                "QBZ",
                "TimeUS,I,S",
                Some("I"),
                (0..4u64).map(|r| le(&[&r.to_le_bytes(), &[r as u8 % 2], &[b'x'; 64]])).collect(),
            ),
            (
                1,
                "QBh",
                "TimeUS,I,V",
                Some("I"),
                (0..5u64).map(|r| le(&[&r.to_le_bytes(), &[3], &(r as i16).to_le_bytes()])).collect(),
            ),
            (
                3,
                "QBh",
                "TimeUS,I,V",
                Some("I"),
                [3u8, 1, 2, 1, 3, 3, 2]
                    .iter()
                    .enumerate()
                    .map(|(r, &k)| le(&[&(r as u64).to_le_bytes(), &[k], &(r as i16).to_le_bytes()]))
                    .collect(),
            ),
            (
                1,
                "QBh",
                "TimeUS,I,V",
                None,
                (0..5u64).map(|r| le(&[&r.to_le_bytes(), &[r as u8 % 2], &(r as i16).to_le_bytes()])).collect(),
            ),
            (
                1,
                "QNh",
                "TimeUS,I,V",
                Some("I"),
                (0..4u64)
                    .map(|r| le(&[&r.to_le_bytes(), &[b'a' + r as u8 % 2; 16], &(r as i16).to_le_bytes()]))
                    .collect(),
            ),
            (
                2,
                "QBa",
                "TimeUS,I,A",
                Some("I"),
                (0..5u64).map(|r| le(&[&r.to_le_bytes(), &[r as u8 % 2], &[r as u8; 64]])).collect(),
            ),
            // More instances than are found by a scan, in a scrambled order.
            (
                40,
                "QBh",
                "TimeUS,I,V",
                Some("I"),
                (0..200u64)
                    .map(|r| le(&[&r.to_le_bytes(), &[(r * 7 % 40) as u8], &(r as i16).to_le_bytes()]))
                    .collect(),
            ),
            (
                2,
                "QBf",
                "TimeUS,I,V",
                Some("I"),
                (0..big).map(|r| le(&[&r.to_le_bytes(), &[(r % 3 == 0) as u8], &(r as f32).to_le_bytes()])).collect(),
            ),
        ];
        for (tables, format, cols, inst, rows) in cases {
            let len = 3 + rows[0].len();
            let fmt = Fmt::new(129, len, "TST", format, cols).unwrap();
            let fi = inst.map(|n| cols.split(',').position(|c| c == n).unwrap());
            let mut data = Vec::new();
            let mut offs = Vec::new();
            for r in &rows {
                offs.push(data.len() + 3);
                data.extend(rec(129, r));
            }
            let implicit: Vec<f64> =
                if fmt.time_field.is_some() { Vec::new() } else { (0..rows.len()).map(|i| i as f64).collect() };
            let (fields, _) = Meta::default().field_meta(&fmt);
            let before = split_instances(decode_table(&data, &fmt, fields.clone(), &offs, &implicit), fi);
            let after = decode_instances(&data, &fmt, fields, fi, offs, implicit);
            assert_eq!(after.len(), tables, "{format} {inst:?}");
            assert_eq!(format!("{after:?}"), format!("{before:?}"), "{format} {inst:?}");
        }
    }

    /// Corrupt or crafted FMTs: a redefinition of FMT itself or of a type already in use,
    /// and a string "TimeUS". None may panic, in parsing, conversion or anonymizing.
    #[test]
    fn hostile_formats() {
        let mut d = Vec::new();
        d.extend(fmt_rec(129, 3 + 8 + 4, "TST", "Qf", "TimeUS,V"));
        let tst = |t: u64, v: f32| {
            let mut b = t.to_le_bytes().to_vec();
            b.extend(v.to_le_bytes());
            rec(129, &b)
        };
        d.extend(tst(1_000_000, 1.5));
        // FMT redefined with a short length, then TST redefined longer.
        d.extend(fmt_rec(FMT_ID, 3 + 2, "FMT", "BB", "Type,Length"));
        d.extend(fmt_rec(129, 3 + 8 + 4 + 64, "TST", "QfZ", "TimeUS,V,S"));
        d.extend(tst(2_000_000, 2.5));
        // A string field named TimeUS.
        d.extend(fmt_rec(131, 3 + 4, "STR", "n", "TimeUS"));
        d.extend(rec(131, b"abcd"));
        let log = parse_bin(&d).unwrap();
        let t = &log.messages["TST"];
        assert_eq!(t.time, vec![1.0, 2.0]);
        assert_eq!(t.num("V").as_deref().unwrap(), &[1.5, 2.5]);
        assert_eq!(log.messages["STR"].len(), 1);
        let _ = crate::convert::bin_to_text(&d);
        let _ = crate::convert::anonymize(&d, (10.0, 20.0), 5.0);
    }

    /// The parallel read gives the file's bytes, for sizes on and off a part's edge.
    #[test]
    fn reads_in_parallel() {
        let dir = std::env::temp_dir().join(format!("dataflash-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for len in [0usize, 1, 4095, 4096, 4097, 100_003] {
            let p = dir.join(format!("{len}.bin"));
            let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
            std::fs::write(&p, &data).unwrap();
            assert_eq!(read_par(&p, 4096).unwrap(), data, "{len} bytes");
            assert_eq!(read_file(&p).unwrap(), data, "{len} bytes");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn text_or_binary() {
        assert!(looks_like_text(b"FMT, 128, 89"));
        assert!(looks_like_text("MSG, 1, Fahrt \u{e4}\r\nATT, 2\t3\n".as_bytes()), "UTF-8 text");
        assert!(!looks_like_text(b"\0\0\0\0\0\0\0\0"), "NUL padding is binary");
        assert!(!looks_like_text(&[0x41, 0x42, 0x01, 0x43]));
    }

    #[test]
    fn many_instances_split_in_one_pass() {
        let n = 20_000;
        let t = MsgTable {
            name: "X".into(),
            base: "X".into(),
            instance: None,
            fields: vec![],
            columns: vec![Column::Num((0..n).map(|i| i as f64).collect())],
            time: (0..n).map(|i| i as f64).collect(),
        };
        let parts = split_instances(t, Some(0));
        assert_eq!(parts.len(), n);
        assert_eq!(parts[7].name, "X[7]");
    }

    #[test]
    fn splits_instances() {
        let t = MsgTable {
            name: "GPS".into(),
            base: "GPS".into(),
            instance: None,
            fields: vec![FieldMeta { name: "I".into(), ..Default::default() }],
            columns: vec![Column::Num(vec![0.0, 1.0, 0.0])],
            time: vec![1.0, 2.0, 3.0],
        };
        let v = split_instances(t, Some(0));
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "GPS[0]");
        assert_eq!(v[0].time, vec![1.0, 3.0]);
    }

    #[test]
    fn filtered_parse_skips_excluded_messages_and_keeps_duration() {
        let mut buf = Vec::new();
        let rec = |id: u8, body: &[u8]| -> Vec<u8> {
            let mut r = vec![HEAD1, HEAD2, id];
            r.extend_from_slice(body);
            r
        };
        let fixed = |s: &str, n: usize| {
            let mut v = vec![0u8; n];
            let b = s.as_bytes();
            v[..b.len().min(n)].copy_from_slice(&b[..b.len().min(n)]);
            v
        };
        let mut fmt_body = vec![129u8, 15];
        fmt_body.extend_from_slice(&fixed("ATT", 4));
        fmt_body.extend_from_slice(&fixed("Qf", 16));
        fmt_body.extend_from_slice(&fixed("TimeUS,Roll", 64));
        buf.extend_from_slice(&rec(FMT_ID, &fmt_body));
        let mut fmt2 = vec![130u8, 15];
        fmt2.extend_from_slice(&fixed("MSG", 4));
        fmt2.extend_from_slice(&fixed("Qf", 16));
        fmt2.extend_from_slice(&fixed("TimeUS,Val", 64));
        buf.extend_from_slice(&rec(FMT_ID, &fmt2));
        for &(id, t_us, v) in
            &[(129u8, 1_000_000u64, 1.0f32), (130u8, 5_000_000u64, 2.0f32), (129u8, 11_000_000u64, 3.0f32)]
        {
            let mut body = t_us.to_le_bytes().to_vec();
            body.extend_from_slice(&v.to_le_bytes());
            buf.extend_from_slice(&rec(id, &body));
        }
        let log = parse_bin_filtered(&buf, |n| n == "MSG").unwrap();
        assert!(log.messages.contains_key("MSG"));
        assert!(!log.messages.contains_key("ATT"));
        assert!((log.duration() - 10.0).abs() < 1e-6, "duration={}", log.duration());
    }
}
