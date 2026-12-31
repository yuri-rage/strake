//! ArduPilot DataFlash log parser (.bin and text .log).
//!
//! Binary parsing indexes every record by message id (learning FMT/FMTU/UNIT/MULT on the
//! way), on every core for a large file, then makes each message type a table whose
//! columns are decoded from the file's bytes, which the log keeps, the first time they are
//! read: opening decodes only the times.

mod convert;
mod files;
mod index;
mod lazy;
mod mapped;
mod matlab;
mod memory;
pub mod notes;
mod removable;
mod slice;
mod text;

use logcore::{FieldMeta, Log, LogFormat, MsgTable};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

pub use convert::{anonymize, anonymize_to, bin_to_text, bin_to_text_to, random_origin, text_to_bin, AnonymizeReport};
pub use files::{embedded_files, EmbeddedFile, FileCopy};
pub use matlab::{bin_to_mat_to, MatReport};
pub use slice::{slice, slice_to, SliceReport};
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
        // Firmware before TimeUS logged TimeMS, first in each message, but for GPS and GPS2:
        // theirs is GPS time, the milliseconds of the week, and T has the time since boot
        // (pymavlink's DFReaderClock_msec reads them so).
        let old_gps = matches!(name, "GPS" | "GPS2");
        let gps_t = columns.iter().position(|c| c == "T").filter(|_| old_gps).filter(numeric);
        let time_ms = columns.iter().take(1).position(|c| c == "TimeMS").filter(numeric);
        let time_field = sample_us
            .map(|i| (i, 1e-6))
            .or_else(|| columns.iter().position(|c| c == "TimeUS").filter(numeric).map(|i| (i, 1e-6)))
            .or_else(|| gps_t.or(time_ms).map(|i| (i, 1e-3)));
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
    parse_file_with(path, keep, &Progress::default())
}

/// How far a log being opened has come, for a progress bar: the bytes of the file brought
/// in from its drive so far (read into memory, or for a mapped file, first reached by the
/// index), out of its size. Shared with the thread opening it; read with
/// [`Progress::get`]. What follows (the rest of the index, the tables) is quick by
/// comparison.
#[derive(Default, Debug)]
pub struct Progress {
    done: std::sync::atomic::AtomicU64,
    total: std::sync::atomic::AtomicU64,
}

impl Progress {
    /// (bytes done, bytes in all): `total` is 0 until the file's size is known. A small file
    /// read in one call counts all its bytes when that call returns.
    pub fn get(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        let total = self.total.load(Relaxed);
        (self.done.load(Relaxed).min(total), total)
    }

    fn start(&self, total: u64) {
        use std::sync::atomic::Ordering::Relaxed;
        self.done.store(0, Relaxed);
        self.total.store(total, Relaxed);
    }

    /// Count everything up to byte `n` as done (for a reader going through a mapped file
    /// it was given by [`open_bytes`]); never less than already counted.
    pub fn reached(&self, n: u64) {
        self.done.fetch_max(n, std::sync::atomic::Ordering::Relaxed);
    }

    /// Count from the start again: a reader that goes through the file a second time (a
    /// faster way given up on) shows that pass, not a bar stuck near the end.
    pub fn restart(&self) {
        self.done.store(0, std::sync::atomic::Ordering::Relaxed);
    }

    fn add(&self, n: u64) {
        self.done.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    }
}

/// [`parse_file_filtered`], reporting how far it has come in `progress`.
pub fn parse_file_with<F: Fn(&str) -> bool>(path: &Path, keep: F, progress: &Progress) -> Result<Log, Error> {
    let (data, mapped, mapped_off_removable) = open_file(path, progress)?;
    let bytes: &[u8] = (*data).as_ref();
    let size = bytes.len() as u64;
    if bytes.is_empty() {
        return Err(Error::Format("empty file".into()));
    }
    let binary = bytes.len() >= 2 && bytes[0] == HEAD1 && bytes[1] == HEAD2;
    // Both kinds keep the file's bytes, which their columns are decoded from as they are
    // read.
    let index_progress = mapped.then_some(progress);
    let mut log = if binary || !looks_like_text(bytes) {
        decode_bin(data, keep, index_progress)?.finish()
    } else {
        // A text log, most likely; if not, the binary parser may still find records.
        match text::parse_text_bytes(data.clone(), index_progress) {
            Ok(log) => log,
            Err(e) => decode_bin(data, keep, index_progress).map_err(|_| e)?.finish(),
        }
    };
    log.path = Some(path.to_path_buf());
    log.file_size = size;
    if mapped_off_removable {
        log.warnings.push(MAPPED_OFF_REMOVABLE.into());
    }
    // (a small log leaves little; the log finder parses folders of them)
    if size >= PAR_READ_MIN as u64 {
        release_freed_memory();
    }
    Ok(log)
}

/// The warning for a log mapped although its drive can go away ([`open_bytes`]).
pub const MAPPED_OFF_REMOVABLE: &str = "it is on a removable drive or network share, and too large to read into \
     memory, so it is read from the drive as needed: if the drive is removed, values not yet read show as zeros. \
     Copy it to this computer to open it safely.";

/// Hand the memory freed while opening a log (the index's lists, a read file's copy) back to
/// the system, on another thread. glibc keeps freed blocks for reuse rather than returning
/// them, about 6 bytes a record after an open: 300 MB for a 2 GiB log.
///
/// One thread trims at a time: a call while it runs has it trim once more when done, so
/// logs opened one after another (a folder scanned) don't start a thread each. Public for
/// readers of other formats that open through [`open_bytes`] (a `.tlog`).
pub fn release_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        static RUNNING: AtomicBool = AtomicBool::new(false);
        static AGAIN: AtomicBool = AtomicBool::new(false);
        AGAIN.store(true, SeqCst);
        if RUNNING.swap(true, SeqCst) {
            return;
        }
        std::thread::spawn(|| loop {
            while AGAIN.swap(false, SeqCst) {
                // SAFETY: no arguments to get wrong; glibc locks each arena while trimming it.
                unsafe { libc::malloc_trim(0) };
            }
            RUNNING.store(false, SeqCst);
            // Asked again after the last check, and no other thread has taken it up: go on.
            if !AGAIN.load(SeqCst) || RUNNING.swap(true, SeqCst) {
                break;
            }
        });
    }
}

pub use mapped::{faults_caught as mapped_faults_caught, unreadable as unreadable_files};

/// Files from this size up are memory-mapped rather than read, when that is safe: their
/// bytes stay in the system's file cache, which it can reclaim, rather than in the
/// app's own memory. (Smaller ones are read: the time and memory either way are small.)
pub const MAP_MIN: u64 = 500 << 20;

/// A file's bytes: memory-mapped from [`MAP_MIN`] up, otherwise read into memory (counted
/// in `progress`); whether it was mapped; and whether it was mapped although on a drive
/// that can go away (see [`should_map`]).
///
/// A mapped file that becomes unreadable while open (an SD card or USB drive pulled, a
/// network share dropped, the file cut short) would crash the process when the missing
/// part is read; [`mapped`] catches that and reads zeros instead (see
/// [`unreadable_files`]).
fn open_file(path: &Path, progress: &Progress) -> Result<(lazy::Bytes, bool, bool), Error> {
    open_bytes(path, progress)
}

/// A file's bytes for a reader that decodes from them as they are read, as a `.bin` log's
/// tables are: mapped from [`MAP_MIN`] up where that is safe, otherwise read (counted in
/// `progress`); whether it was mapped; and whether it was mapped although on a drive that
/// can go away, which the log is to warn of (a fault there reads zeros: see
/// [`unreadable_files`]).
pub fn open_bytes(path: &Path, progress: &Progress) -> Result<(logcore::Bytes, bool, bool), Error> {
    Ok(match open_mapped(path, progress, MAP_MIN)? {
        (Some(map), vanish) => (Arc::new(map), true, vanish),
        (None, _) => (Arc::new(read_file(path, progress)?), false, false),
    })
}

/// The file mapped, when it is `min` bytes or more and mapping it is safe (see
/// [`should_map`]), and whether its drive can go away; None when it is to be read.
fn open_mapped(path: &Path, progress: &Progress, min: u64) -> Result<(Option<mapped::Mapped>, bool), Error> {
    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    progress.start(len);
    if len >= min {
        let vanish = removable::may_vanish(path);
        if should_map(len, vanish, memory::available()) {
            return Ok((mapped::map(&file, path), vanish));
        }
    }
    Ok((None, false))
}

/// Run `parse` on a file's bytes, for a reader that takes them all at once (a `.tlog`, a
/// CSV file): mapped where that is safe, as a `.bin` log is (the bytes then stay in the
/// system's file cache, which it can reclaim, not in this process's memory), and read
/// otherwise. From [`PAR_READ_MIN`] up rather than [`MAP_MIN`]: the mapping is released
/// as soon as `parse` returns, so it holds none of the few guarded slots for long, and
/// reading would cost the file's whole size in memory meanwhile. If a mapped file's bytes go
/// away while `parse` reads them (its drive removed), an I/O error rather than what `parse`
/// made of the zeros read since, whether that was a value or an error.
pub fn with_file<T, E: From<Error>>(
    path: &Path,
    progress: &Progress,
    parse: impl FnOnce(&[u8]) -> Result<T, E>,
) -> Result<T, E> {
    match open_mapped(path, progress, PAR_READ_MIN as u64)? {
        (Some(map), _) => {
            let out = parse(map.as_ref());
            if map.lost() {
                let e = std::io::Error::other(format!("{} became unreadable while it was read", path.display()));
                return Err(Error::Io(e).into());
            }
            out
        }
        (None, _) => parse(&read_file(path, progress).map_err(Error::from)?),
    }
}

/// Whether to map a file of `len` bytes (from [`MAP_MIN`] up) rather than read it, given
/// whether its drive can go away and the memory available (if known).
///
/// On a fixed drive, always. On one that can go away, only when reading it would take
/// more than half the memory available: reading keeps its values whole if the drive goes,
/// but reading a file that size pushes the system into swap, the likelier trouble (and a
/// drive pulled from under a mapped file costs only the values not yet read). When the
/// memory available is unknown, read.
fn should_map(len: u64, may_vanish: bool, available: Option<u64>) -> bool {
    !may_vanish || available.is_some_and(|a| len > a / 2)
}

/// Files below this are read on one thread.
const PAR_READ_MIN: usize = 16 << 20;
/// The part of a file each thread reads at a time.
const READ_CHUNK: usize = 8 << 20;

/// Read a whole file, as `std::fs::read` does, on several threads at once for a large one
/// (one thread copies from the system's file cache at about 2 GB/s).
fn read_file(path: &Path, progress: &Progress) -> std::io::Result<Vec<u8>> {
    #[cfg(any(unix, windows))]
    {
        let len = std::fs::metadata(path)?.len();
        if len >= PAR_READ_MIN as u64 && rayon::current_num_threads() > 1 {
            return read_par(path, READ_CHUNK, progress);
        }
    }
    let data = std::fs::read(path)?;
    progress.add(data.len() as u64);
    Ok(data)
}

/// [`read_file`] on every core, `chunk` bytes at a time.
#[cfg(any(unix, windows))]
fn read_par(path: &Path, chunk: usize, progress: &Progress) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek};
    let mut file = std::fs::File::open(path)?;
    let len = usize::try_from(file.metadata()?.len()).map_err(std::io::Error::other)?;
    let mut buf = vec![0u8; len];
    let got = buf
        .par_chunks_mut(chunk)
        .enumerate()
        .map(|(i, part)| {
            let got = read_at(&file, part, (i * chunk) as u64);
            progress.add(part.len() as u64);
            got
        })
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

/// Result of indexing a binary log: formats and every record in file order.
pub struct Scan {
    /// Format per message id.
    pub fmts: Vec<Option<Fmt>>,
    /// Every valid record: see [`Records`].
    pub records: Records,
    /// Bytes that were not part of any valid record, besides `cut_off`'s.
    pub skipped: usize,
    pub cut_off: Option<CutOff>,
}

/// A last record cut short by the end of the file, as when the vehicle loses power while
/// logging: no sign of damage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CutOff {
    /// Its message id.
    pub id: u8,
    /// The bytes of it there are.
    pub bytes: usize,
}

/// Index a binary DataFlash log in one sequential pass, resynchronizing on corrupt bytes.
pub fn scan(data: &[u8]) -> Scan {
    let mut records = Records {
        offs: lazy::Offsets::Packed { lo: Vec::with_capacity(data.len() / 40), starts: Vec::new() },
        ids: Vec::with_capacity(data.len() / 40),
    };
    let (fmts, _, skipped, cut_off) = scan_with(data, |pos, id, _| {
        records.offs.push_ascending(pos);
        records.ids.push(id);
    });
    Scan { fmts, records, skipped, cut_off }
}

/// The records of a [`Scan`], in file order: 5 bytes each (a 4-byte offset, past 4 GiB
/// with where each 4 GiB block starts, and the message id).
pub struct Records {
    offs: lazy::Offsets,
    ids: Vec<u8>,
}

impl Records {
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// (offset of the 0xA3 header byte, message id) for every record.
    pub fn iter(&self) -> impl Iterator<Item = (usize, u8)> + '_ {
        self.offs.iter().zip(self.ids.iter().copied())
    }
}

/// [`scan`]'s pass, calling `on_record(offset, id, format)` for every valid record in file
/// order instead of collecting them. A type's format is final when its first record is
/// seen: the first definition stands. Returns the formats, units, bytes skipped and a last
/// record cut off.
fn scan_with(
    data: &[u8],
    mut on_record: impl FnMut(usize, u8, &Fmt),
) -> (Vec<Option<Fmt>>, Meta, usize, Option<CutOff>) {
    let mut fmts: Vec<Option<Fmt>> = vec![None; 256];
    fmts[FMT_ID as usize] = fmt_fmt();
    let mut meta = Meta::default();
    let mut skipped = 0usize;
    let mut cut_off = None;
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
            cut_off = Some(CutOff { id, bytes: n - pos });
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
    (fmts, meta, skipped, cut_off)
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

impl Meta {
    /// Unit label of a field from FMTU/UNIT, if logged.
    pub fn unit(&self, fmt: &Fmt, field: usize) -> Option<String> {
        let (u, _) = self.fmtu.get(&fmt.id)?;
        let c = u.chars().nth(field)?;
        self.units.get(&c).cloned()
    }

    /// Multiplier of a field from FMTU/MULT, if logged.
    pub fn mult(&self, fmt: &Fmt, field: usize) -> Option<f64> {
        let (_, m) = self.fmtu.get(&fmt.id)?;
        let c = m.chars().nth(field)?;
        self.mults.get(&c).copied()
    }
}

/// Parse an in-memory DataFlash binary log.
pub fn parse_bin(data: &[u8]) -> Result<Log, Error> {
    parse_bin_filtered(data, |_| true)
}

/// Parse an in-memory DataFlash binary log, decoding only message types for which
/// `keep(name)` returns `true`. Timestamps of all records are still tracked so
/// `log.t_min`, `log.t_max`, and `log.duration()` match a full parse.
/// (The log keeps a copy of `data`, which its columns are decoded from.)
pub fn parse_bin_filtered<F: Fn(&str) -> bool>(data: &[u8], keep: F) -> Result<Log, Error> {
    Ok(decode_bin(Arc::new(data.to_vec()), keep, None)?.finish())
}

/// A binary log's tables, not yet derived from.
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

fn decode_bin<F: Fn(&str) -> bool>(data: lazy::Bytes, keep: F, progress: Option<&Progress>) -> Result<Decoded, Error> {
    let bytes: &[u8] = (*data).as_ref();
    // Pass 1: each kept type's record offsets, and the times.
    let index::Index { fmts, meta, skipped, cut_off, segs, span, records } = index::index(bytes, keep, progress);
    if records == 0 {
        return Err(Error::Format("no DataFlash records found".into()));
    }

    // Pass 2: each kept message type's tables, in parallel, each type's offsets freed as
    // soon as its tables hold them. Nothing is decoded: the index has the times.
    let fmts: Vec<Option<Arc<Fmt>>> = fmts.into_iter().map(|f| f.map(Arc::new)).collect();
    let tables: Vec<Vec<MsgTable>> = segs
        .into_par_iter()
        .enumerate()
        .filter(|(id, segs)| !segs.is_empty() && fmts[*id].is_some())
        .map(|(id, segs)| {
            let fmt = fmts[id].as_ref().unwrap();
            let (fields, inst) = meta.field_meta(fmt);
            split_rows(bytes, fmt, fields, inst, segs, |fields, offs, times| {
                lazy::lazy_table(&data, fmt, fields, offs, times)
            })
        })
        .collect();

    let mut log = Log::new(LogFormat::DataFlashBin);
    for t in tables.into_iter().flatten() {
        log.messages.insert(t.name.clone(), t);
    }
    if skipped > 0 {
        log.warnings.push(format!("{skipped} bytes skipped (corrupt or unknown records)"));
    }
    if let Some((c, f)) = cut_off.and_then(|c| Some((c, fmts[c.id as usize].as_ref()?))) {
        log.remarks.push(format!(
            "The file ends partway through its last record ({}, {} of {} bytes)",
            f.name, c.bytes, f.len
        ));
    }
    Ok(Decoded { log, span })
}

/// Rows above which a table's columns are decoded in parallel.
const PAR_COLUMNS_ROWS: usize = 100_000;

/// Every column of the records at `offs`, decoded now: what a lazy table reads as.
#[cfg(test)]
fn decode_table(data: &[u8], fmt: &Fmt, fields: Vec<FieldMeta>, offs: &[usize], implicit: &[f64]) -> MsgTable {
    let columns: Vec<logcore::Column> =
        (0..fmt.format.len()).map(|f| lazy::decode_column(data, fmt, f, offs.len(), |i| offs[i])).collect();
    let time = match fmt.time_field {
        Some((i, scale)) => columns[i].as_num().unwrap().iter().map(|v| v * scale).collect(),
        None => implicit.to_vec(),
    };
    MsgTable { name: fmt.name.clone(), base: fmt.name.clone(), instance: None, fields, columns, time }
}

/// The tables `make(fields, offsets, times)` makes of the records in `segs`: one, or one
/// for each instance, as [`split_instances`] would split them, with the rows split before
/// the table is made, so each instance's table is made directly (a raw IMU log's GYR or ACC
/// is most of the log). Segments are split in parallel, and freed as they are copied.
fn split_rows(
    data: &[u8],
    fmt: &Fmt,
    fields: Vec<FieldMeta>,
    inst: Option<usize>,
    segs: Vec<index::Seg>,
    make: impl Fn(Vec<FieldMeta>, lazy::Offsets, Vec<f64>) -> MsgTable + Sync,
) -> Vec<MsgTable> {
    use index::Seg;
    // No instance field, or one that `split_instances` leaves whole (not numeric).
    let Some(fi) = inst.filter(|&fi| fi < fmt.format.len() && !is_str(fmt.format[fi]) && fmt.format[fi] != 'a') else {
        let (offs, times) = lazy::join(segs);
        return vec![make(fields, offs, times)];
    };
    // The instance as `split_instances` reads it: the field's value as an integer. (A
    // column decoded as f32 holds these types' values exactly, so this is its value.)
    let (c, fo) = (fmt.format[fi], fmt.offsets[fi]);
    let key = |o: usize| decode_num(c, data, o + fo) as i64;
    // Each segment's rows by instance, in file order. Rows usually alternate between a few
    // instances (each sensor in turn), so they are found by a scan; by a map only past that
    // (a corrupt log can hold thousands of instance values).
    let split: Vec<Vec<(i64, Seg)>> = segs
        .into_par_iter()
        .map(|seg| {
            const SCAN_INSTANCES: usize = 16;
            let mut groups: Vec<(i64, Seg)> = Vec::new();
            let mut index: HashMap<i64, usize> = HashMap::new();
            for (o, &t) in seg.offs.iter().zip(&seg.times) {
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
                    groups.push((k, Seg::default()));
                    if !index.is_empty() {
                        index.insert(k, groups.len() - 1);
                    }
                    groups.len() - 1
                });
                groups[g].1.offs.push_ascending(o);
                groups[g].1.times.push(t);
            }
            groups
        })
        .collect();
    // Each instance's pieces, segment after segment.
    let mut keys: Vec<i64> = split.iter().flatten().map(|g| g.0).collect();
    keys.sort_unstable();
    keys.dedup();
    let mut pieces: Vec<Vec<Seg>> = keys.iter().map(|_| Vec::new()).collect();
    for (k, seg) in split.into_iter().flatten() {
        pieces[keys.binary_search(&k).unwrap()].push(seg);
    }
    // One instance, the usual case: one table, named for its message alone.
    if let [k] = keys[..] {
        let (offs, times) = lazy::join(pieces.pop().unwrap());
        let mut table = make(fields, offs, times);
        table.instance = Some(k);
        return vec![table];
    }
    pieces
        .into_par_iter()
        .zip(keys)
        .map(|(p, k)| {
            let (offs, times) = lazy::join(p);
            let mut t = make(fields.clone(), offs, times);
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
            let columns = table.take_columns(&idx);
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
    use logcore::Column;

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

    /// Logs from before TimeUS: GPS's TimeMS is the time of the GPS week, not since boot, and
    /// must not become the time of its rows or of the untimed events after them.
    #[test]
    fn old_gps_times_are_since_boot() {
        let mut d = fmt_rec(129, 3 + 4 + 4, "ATT", "If", "TimeMS,Roll");
        d.extend(fmt_rec(130, 3 + 1 + 4 + 2 + 4, "GPS", "BIHI", "Status,TimeMS,Week,T"));
        d.extend(fmt_rec(131, 3 + 1, "EV", "B", "Id"));
        for ms in [45_000u32, 46_000] {
            d.extend(rec(129, &[ms.to_le_bytes(), 1f32.to_le_bytes()].concat()));
            let mut b = vec![3u8];
            b.extend((500_000_000 + ms).to_le_bytes());
            b.extend(1871u16.to_le_bytes());
            b.extend((ms + 100).to_le_bytes());
            d.extend(rec(130, &b));
            d.extend(rec(131, &[10]));
        }
        let log = parse_bin(&d).unwrap();
        assert_eq!(log.messages["GPS"].time, vec![45.1, 46.1]);
        assert_eq!(log.messages["EV"].time, vec![45.1, 46.1]);
        assert_eq!((log.t_min, log.t_max), (45.0, 46.1));
        assert!(log.warnings.is_empty(), "{:?}", log.warnings);
        // 17 leap seconds in November 2015.
        let utc = 315_964_800.0 + 1871.0 * 604_800.0 + 500_000.0 - 0.1 - 17.0;
        assert!((log.utc_offset.unwrap() - utc).abs() < 1e-3, "{:?}", log.utc_offset);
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

    /// A last record cut off by the end of the file is remarked on; bytes that are no record
    /// are warned about, wherever they are.
    #[test]
    fn a_cut_off_last_record_is_no_damage() {
        let mut d = fmt_rec(129, 3 + 8, "TST", "Q", "TimeUS");
        let mid = d.len() + 11;
        for t in 1..=3u64 {
            d.extend(rec(129, &(t * 1_000_000).to_le_bytes()));
        }
        let read = |d: &[u8]| {
            let log = parse_bin(d).unwrap();
            (log.messages["TST"].len(), log.warnings, log.remarks)
        };
        let remark = vec!["The file ends partway through its last record (TST, 7 of 11 bytes)".to_string()];
        let warning = vec!["5 bytes skipped (corrupt or unknown records)".to_string()];
        assert_eq!(read(&d), (3, vec![], vec![]));
        let cut = &d[..d.len() - 4];
        assert_eq!(read(cut), (2, vec![], remark.clone()));
        let damaged = |d: &[u8]| {
            let mut d = d.to_vec();
            d.splice(mid..mid, [0u8; 5]);
            d
        };
        assert_eq!(read(&damaged(&d)), (3, warning.clone(), vec![]));
        assert_eq!(read(&damaged(cut)), (2, warning.clone(), remark));
        // Not a record: damage at the end too.
        let mut end = d.clone();
        end.extend([0u8; 7]);
        assert_eq!(read(&end).1.len(), 1);
        assert!(read(&end).2.is_empty());
    }

    /// A 64-bit integer an f64 rounds (a DroneCAN unique ID's half) reads whole as bytes.
    #[test]
    fn numeric_field_bytes() {
        let uid = 0x1D00_2E00_0451_3231u64;
        let mut d = fmt_rec(129, 3 + 8 + 8, "UID", "QQ", "TimeUS,UID1");
        let mut b = 1_000_000u64.to_le_bytes().to_vec();
        b.extend(uid.to_le_bytes());
        d.extend(rec(129, &b));
        let log = parse_bin(&d).unwrap();
        let t = &log.messages["UID"];
        assert_ne!(t.num("UID1").unwrap()[0] as u64, uid);
        assert_eq!(t.bytes("UID1"), Some(vec![uid.to_le_bytes().to_vec()]));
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
            let whole = decode_table(&data, &fmt, fields.clone(), &offs, &implicit);
            let times = whole.time.clone();
            let before = format!("{:?}", split_instances(whole, fi));
            let bytes: lazy::Bytes = Arc::new(data.clone());
            let fmt_arc = Arc::new(fmt.clone());
            // In one segment, and in several (as a large file's index gives them).
            for pieces in [1, 3, 7] {
                let size = offs.len().div_ceil(pieces);
                let segs = offs
                    .chunks(size)
                    .zip(times.chunks(size))
                    .map(|(o, t)| index::Seg {
                        offs: lazy::Offsets::build(o.iter().copied(), o.len()),
                        times: t.to_vec(),
                    })
                    .collect();
                let after = split_rows(&data, &fmt, fields.clone(), fi, segs, |fields, o, imp| {
                    lazy::lazy_table(&bytes, &fmt_arc, fields, o, imp)
                });
                assert_eq!(after.len(), tables, "{format} {inst:?}");
                assert_eq!(format!("{after:?}"), before, "{format} {inst:?} in {pieces}");
            }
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
    fn maps_off_a_removable_drive_only_when_too_large_to_read() {
        const GB: u64 = 1 << 30;
        assert!(should_map(GB, false, Some(64 * GB)), "a fixed drive: always");
        assert!(should_map(GB, false, None));
        assert!(!should_map(GB, true, Some(16 * GB)), "removable, fits: read");
        assert!(should_map(8 * GB, true, Some(12 * GB)), "removable, more than half: map");
        assert!(!should_map(8 * GB, true, None), "removable, memory unknown: read");
    }

    #[test]
    fn reads_in_parallel() {
        let dir = std::env::temp_dir().join(format!("dataflash-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for len in [0usize, 1, 4095, 4096, 4097, 100_003] {
            let p = dir.join(format!("{len}.bin"));
            let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
            std::fs::write(&p, &data).unwrap();
            // Each counts every byte it reads, once.
            let pr = Progress::default();
            pr.start(len as u64);
            assert_eq!(read_par(&p, 4096, &pr).unwrap(), data, "{len} bytes");
            assert_eq!(pr.done.load(std::sync::atomic::Ordering::Relaxed), len as u64);
            pr.start(len as u64);
            assert_eq!(read_file(&p, &pr).unwrap(), data, "{len} bytes");
            assert_eq!(pr.get(), (len as u64, len as u64));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn whole_file_parsers_get_every_byte_read_or_mapped() {
        let dir = std::env::temp_dir().join(format!("dataflash-with-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Below the threshold (read) and above it (mapped, where the folder allows).
        for len in [10usize, PAR_READ_MIN + 4097] {
            let p = dir.join(format!("{len}.dat"));
            let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
            std::fs::write(&p, &data).unwrap();
            let got = with_file(&p, &Progress::default(), |b| Ok::<_, Error>(b.to_vec())).unwrap();
            assert!(got == data, "{len} bytes");
            // The parser's own error comes back as it is.
            let e = with_file(&p, &Progress::default(), |_| Err::<(), _>(Error::Format("nope".into())));
            assert_eq!(e.unwrap_err().to_string(), "not a DataFlash log: nope");
        }
        assert!(with_file(&dir.join("missing"), &Progress::default(), |_| Ok::<_, Error>(())).is_err());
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
