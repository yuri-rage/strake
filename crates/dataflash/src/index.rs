//! Pass 1 of loading a binary log: every kept record's offset, by type, and the times.
//!
//! [`index_seq`] walks the file from start to end. [`index_par`] gives the same result on
//! every core: the file is cut into chunks, each walked on its own, and the chunks joined
//! where their walks meet. A walk's steps depend on the formats known at each point, which
//! the sequential walk learns as it goes, so each chunk walks with every format found
//! anywhere in the file, and the result is checked afterwards against the formats as the
//! sequential walk would have known them. When it does not hold (a corrupt or crafted
//! log), the sequential walk is used instead.

use crate::{decode_num, learn_fmt, read_meta, scan_with, CutOff, Fmt, Meta, FMT_ID, FMT_LEN, HEAD1, HEAD2};
use logcore::offsets::Offsets;
use logcore::TimeSpan;
use rayon::prelude::*;

/// Pass 1's result: what decoding needs from the file besides its bytes.
pub(crate) struct Index {
    /// Format per message id.
    pub fmts: Vec<Option<Fmt>>,
    pub meta: Meta,
    /// Bytes that were not part of any valid record, besides `cut_off`'s.
    pub skipped: usize,
    pub cut_off: Option<CutOff>,
    /// Per message id, its kept records, in file order, in one segment or several (one per
    /// stretch of the file indexed on its own, not joined into one, which would copy them).
    pub segs: Vec<Vec<Seg>>,
    pub span: TimeSpan,
    /// Valid records of any type, kept or not.
    pub records: usize,
}

/// Some of a message type's kept records, in file order.
#[derive(Default)]
pub(crate) struct Seg {
    /// Each record's body offset, 4 bytes each: every record of a large log has one.
    pub offs: Offsets,
    /// Each record's time: its own timestamp in seconds, whatever its value, or for a type
    /// without one, the last valid time before it (0 before any).
    pub times: Vec<f64>,
}

impl Seg {
    pub fn len(&self) -> usize {
        self.offs.len()
    }
}

/// Index `data`, on every core when it is large enough to gain from it. `keep(name)` says
/// which types' offsets to keep (asked once a type).
///
/// `progress`, if given, counts the bytes the first pass reaches: the first to read a
/// mapped file's pages from its drive.
pub(crate) fn index(data: &[u8], keep: impl Fn(&str) -> bool, progress: Option<&crate::Progress>) -> Index {
    if data.len() >= PAR_MIN && rayon::current_num_threads() > 1 {
        let chunk = (data.len() / (rayon::current_num_threads() * 4)).max(MIN_CHUNK);
        if let Some(idx) = index_par(data, &keep, chunk, PREFIX, progress) {
            return idx;
        }
    }
    index_seq(data, keep)
}

/// Files below this are indexed on one thread.
const PAR_MIN: usize = 16 << 20;
/// The smallest chunk worth a thread of its own.
const MIN_CHUNK: usize = 1 << 20;
/// Record starts each chunk keeps, at its own start, to find where the walk coming from
/// the chunk before meets its own. Walks from different points in the same bytes meet
/// within a record or two in a valid log.
const PREFIX: usize = 256;

/// The reference: one walk from the start of the file.
pub(crate) fn index_seq(data: &[u8], keep: impl Fn(&str) -> bool) -> Index {
    let mut keep_id: [Option<bool>; 256] = [None; 256];
    let mut offsets = vec![Offsets::default(); 256];
    let mut times: Vec<Vec<f64>> = vec![Vec::new(); 256];
    let mut last_time = 0.0f64;
    let mut span = TimeSpan::default();
    let mut records = 0usize;
    let (fmts, meta, skipped, cut_off) = scan_with(data, |pos, id, fmt| {
        records += 1;
        let kept = *keep_id[id as usize].get_or_insert_with(|| keep(&fmt.name));
        match fmt.time_field {
            Some((i, scale)) => {
                let t = decode_num(fmt.format[i], &data[pos + 3..pos + fmt.len], fmt.offsets[i]) * scale;
                if t.is_finite() && t > 0.0 {
                    last_time = t;
                    span.add(t);
                }
                if kept {
                    times[id as usize].push(t);
                }
            }
            None => {
                if kept {
                    times[id as usize].push(last_time);
                }
            }
        }
        if kept {
            offsets[id as usize].push_ascending(pos + 3);
        }
    });
    let segs = offsets
        .into_iter()
        .zip(times)
        .map(|(offs, times)| if offs.is_empty() { Vec::new() } else { vec![Seg { offs, times }] })
        .collect();
    Index { fmts, meta, skipped, cut_off, segs, span, records }
}

/// One step of the walk at `pos` (`pos + 3 <= data.len()`), with formats `fmts`.
enum Step {
    /// A record of this length and type.
    Record(usize, u8),
    /// Not a record here: on to the next byte.
    Skip,
    /// A record that runs past the end of the file: the walk ends.
    Overrun(u8),
}

#[inline]
fn step(data: &[u8], fmts: &[Option<Fmt>], pos: usize) -> Step {
    if data[pos] != HEAD1 || data[pos + 1] != HEAD2 {
        return Step::Skip;
    }
    let id = data[pos + 2];
    match &fmts[id as usize] {
        None => Step::Skip,
        Some(f) if pos + f.len > data.len() => Step::Overrun(id),
        Some(f) => Step::Record(f.len, id),
    }
}

/// How a walk ended.
#[derive(Clone, Copy, Default)]
struct Stop {
    /// Where: the first position at or past the end it was given, or the file's length
    /// once no more records fit.
    pos: usize,
    /// A record cut short by the end of the file: its position and type.
    overrun: Option<(usize, u8)>,
    /// Bytes at the end of the file too few for a header, which the sequential index does
    /// not count as skipped.
    tail: usize,
}

/// Walk from `pos` while it is below `end`, calling `on_record(pos, id)` for each record,
/// until it returns `false`.
fn walk(
    data: &[u8],
    fmts: &[Option<Fmt>],
    mut pos: usize,
    end: usize,
    mut on_record: impl FnMut(usize, u8) -> bool,
) -> Stop {
    let n = data.len();
    while pos < end {
        if pos + 3 > n {
            return Stop { pos: n, overrun: None, tail: n - pos };
        }
        match step(data, fmts, pos) {
            Step::Skip => pos += 1,
            Step::Overrun(id) => return Stop { pos: n, overrun: Some((pos, id)), tail: 0 },
            Step::Record(len, id) => {
                if !on_record(pos, id) {
                    break;
                }
                pos += len;
            }
        }
    }
    Stop { pos, ..Stop::default() }
}

/// Pass 1's work for one stretch of the walk, made to be joined to the stretches before
/// and after it.
struct Part<'a> {
    data: &'a [u8],
    fmts: &'a [Option<Fmt>],
    keep: &'a [bool; 256],
    /// Types whose records the joining reads again: FMT, UNIT, MULT, FMTU.
    special: &'a [bool; 256],
    offsets: Vec<Offsets>,
    /// [`Index::times`], for this stretch.
    times: Vec<Vec<f64>>,
    /// Per type without a timestamp, how many of `times`' first entries came before this
    /// stretch's first time, and so take the time the stretches before it ended on.
    lead: Vec<usize>,
    /// The last valid time in this stretch.
    last_time: Option<f64>,
    span: TimeSpan,
    /// Bytes in records, and the records.
    bytes: usize,
    records: usize,
    /// Positions of the `special` records.
    specials: Vec<usize>,
    /// Per type, the position of its first record here (`usize::MAX`: none).
    first: Vec<usize>,
}

impl<'a> Part<'a> {
    fn new(data: &'a [u8], fmts: &'a [Option<Fmt>], keep: &'a [bool; 256], special: &'a [bool; 256]) -> Self {
        Part {
            data,
            fmts,
            keep,
            special,
            offsets: vec![Offsets::default(); 256],
            times: vec![Vec::new(); 256],
            lead: vec![0; 256],
            last_time: None,
            span: TimeSpan::default(),
            bytes: 0,
            records: 0,
            specials: Vec::new(),
            first: vec![usize::MAX; 256],
        }
    }

    fn push(&mut self, pos: usize, id: u8) {
        let fmt = self.fmts[id as usize].as_ref().unwrap();
        let i = id as usize;
        self.bytes += fmt.len;
        self.records += 1;
        if self.first[i] == usize::MAX {
            self.first[i] = pos;
        }
        if self.special[i] {
            self.specials.push(pos);
        }
        let kept = self.keep[i];
        match fmt.time_field {
            Some((f, scale)) => {
                let t = decode_num(fmt.format[f], &self.data[pos + 3..pos + fmt.len], fmt.offsets[f]) * scale;
                if t.is_finite() && t > 0.0 {
                    self.last_time = Some(t);
                    self.span.add(t);
                }
                if kept {
                    self.times[i].push(t);
                }
            }
            None if kept => {
                // The time before this stretch's first one is filled in when joining.
                if self.last_time.is_none() {
                    self.lead[i] += 1;
                }
                self.times[i].push(self.last_time.unwrap_or(0.0));
            }
            None => {}
        }
        if kept {
            self.offsets[i].push_ascending(pos + 3);
        }
    }
}

/// A chunk's own walk: its first record starts, and the work from there to its end.
struct Chunk<'a> {
    start: usize,
    end: usize,
    prefix: Vec<usize>,
    rest: Part<'a>,
    /// Where the walk stopped.
    exit: Stop,
}

/// Every format an FMT record anywhere in `data` defines (the first for each type, as the
/// walk keeps), whether or not the walk reaches that record.
fn all_formats(data: &[u8], chunk: usize, progress: Option<&crate::Progress>) -> Vec<Option<Fmt>> {
    let n = data.len();
    let found: Vec<Vec<Option<Fmt>>> = (0..n.div_ceil(chunk))
        .into_par_iter()
        .map(|c| {
            let mut fmts: Vec<Option<Fmt>> = vec![None; 256];
            let end = ((c + 1) * chunk).min(n);
            let mut p = c * chunk;
            while p < end {
                // The next header byte, then the rest of an FMT header after it.
                match data[p..end].iter().position(|&b| b == HEAD1) {
                    None => break,
                    Some(k) => p += k,
                }
                if p + FMT_LEN <= n && data[p + 1] == HEAD2 && data[p + 2] == FMT_ID {
                    learn_fmt(&mut fmts, &data[p + 3..p + FMT_LEN]);
                }
                p += 1;
            }
            if let Some(pr) = progress {
                pr.add((end - c * chunk) as u64);
            }
            fmts
        })
        .collect();
    let mut fmts: Vec<Option<Fmt>> = vec![None; 256];
    fmts[FMT_ID as usize] = crate::fmt_fmt();
    for f in found {
        for (all, f) in fmts.iter_mut().zip(f) {
            if all.is_none() {
                *all = f;
            }
        }
    }
    fmts
}

/// [`index_seq`]'s result, on every core, in chunks of `chunk` bytes, each keeping `prefix`
/// record starts; `None` when the formats the walk met do not match those found in advance.
pub(crate) fn index_par(
    data: &[u8],
    keep: &impl Fn(&str) -> bool,
    chunk: usize,
    prefix: usize,
    progress: Option<&crate::Progress>,
) -> Option<Index> {
    let n = data.len();
    let chunk = chunk.max(1);
    let fmts = all_formats(data, chunk, progress);
    let mut keep_id = [false; 256];
    let mut special = [false; 256];
    for (i, f) in fmts.iter().enumerate() {
        if let Some(f) = f {
            keep_id[i] = keep(&f.name);
            special[i] = i == FMT_ID as usize || matches!(f.name.as_str(), "UNIT" | "MULT" | "FMTU");
        }
    }
    let (fmts, keep_id, special) = (&fmts[..], &keep_id, &special);

    // Each chunk's walk, from its first byte.
    let chunks: Vec<Chunk> = (0..n.div_ceil(chunk))
        .into_par_iter()
        .map(|c| {
            let (start, end) = (c * chunk, ((c + 1) * chunk).min(n));
            let mut prefix_pos = Vec::new();
            let mut rest = Part::new(data, fmts, keep_id, special);
            let exit = walk(data, fmts, start, end, |pos, id| {
                if prefix_pos.len() < prefix {
                    prefix_pos.push(pos);
                } else {
                    rest.push(pos, id);
                }
                true
            });
            Chunk { start, end, prefix: prefix_pos, rest, exit }
        })
        .collect();

    // Join them: follow the walk from the start of the file into each chunk until it meets
    // that chunk's own walk, from where the chunk's work is the walk's.
    let mut parts: Vec<Part> = Vec::with_capacity(chunks.len() * 2);
    let mut stop = Stop::default();
    for ch in chunks {
        let pos = stop.pos;
        if pos >= n {
            break;
        }
        debug_assert!(pos >= ch.start);
        let mut head = Part::new(data, fmts, keep_id, special);
        // Where in the chunk's prefix the walk joins it, walking on alone until it does.
        let mut joined = ch.prefix.binary_search(&pos).ok();
        if joined.is_none() && pos < ch.end {
            let alone = walk(data, fmts, pos, ch.end, |p, id| {
                if let Ok(j) = ch.prefix.binary_search(&p) {
                    joined = Some(j);
                    return false;
                }
                head.push(p, id);
                true
            });
            if joined.is_none() {
                // Never met: the walk itself covers the chunk.
                stop = alone;
                parts.push(head);
                continue;
            }
        }
        match joined {
            Some(j) => {
                for &p in &ch.prefix[j..] {
                    head.push(p, data[p + 2]);
                }
                parts.push(head);
                parts.push(ch.rest);
                stop = ch.exit;
            }
            // The walk passed the whole chunk inside one record (a chunk shorter than a
            // record).
            None => parts.push(head),
        }
    }

    // The formats as the walk learned them, in order; they must be the ones it walked with.
    let mut learned: Vec<Option<Fmt>> = vec![None; 256];
    learned[FMT_ID as usize] = crate::fmt_fmt();
    let mut defined_at = [0usize; 256];
    let mut meta = Meta::default();
    for &p in parts.iter().flat_map(|pt| &pt.specials) {
        let id = data[p + 2];
        let fmt = fmts[id as usize].as_ref().unwrap();
        let body = &data[p + 3..p + fmt.len];
        if id == FMT_ID {
            if let Some(t) = learn_fmt(&mut learned, body) {
                defined_at[t as usize] = p;
            }
        } else {
            // A UNIT, MULT or FMTU record, by the walk's formats; checked below.
            read_meta(&mut meta, fmt, body);
        }
    }
    let mut first = [usize::MAX; 256];
    for pt in &parts {
        for (f, &p) in first.iter_mut().zip(&pt.first) {
            if *f == usize::MAX {
                *f = p;
            }
        }
    }
    // A type the walk met (a record, or one cut short at the end) was known there, as the
    // walk knew it.
    let met = |id: usize, p: usize| {
        id == FMT_ID as usize || (learned[id].is_some() && learned[id] == fmts[id] && p > defined_at[id])
    };
    if !(0..256).all(|id| first[id] == usize::MAX || met(id, first[id])) {
        return None;
    }
    if let Some((p, id)) = stop.overrun {
        if !met(id as usize, p) {
            return None;
        }
    }

    // Each type's offsets and times, stretch after stretch; implicit times before a
    // stretch's first time are the time the stretches before it ended on.
    let mut last = 0.0f64;
    let mut span = TimeSpan::default();
    let (mut bytes, mut records) = (0usize, 0usize);
    let mut segs: Vec<Vec<Seg>> = (0..256).map(|_| Vec::new()).collect();
    for mut pt in parts {
        for (imp, &k) in pt.times.iter_mut().zip(&pt.lead) {
            imp[..k].fill(last);
        }
        if let Some(t) = pt.last_time {
            last = t;
        }
        span.merge(pt.span);
        bytes += pt.bytes;
        records += pt.records;
        for (id, (offs, times)) in pt.offsets.into_iter().zip(pt.times).enumerate() {
            if !offs.is_empty() {
                segs[id].push(Seg { offs, times });
            }
        }
    }
    let cut_off = stop.overrun.map(|(p, id)| CutOff { id, bytes: n - p });
    let skipped = n - bytes - stop.tail - cut_off.map_or(0, |c| c.bytes);
    Some(Index { fmts: learned, meta, skipped, cut_off, segs, span, records })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{fmt_rec, rec};

    /// The parts of an index that must match, as text (times by their bits).
    fn summary(idx: Index) -> String {
        let bits =
            |v: &Vec<Vec<f64>>| v.iter().map(|x| x.iter().map(|t| t.to_bits()).collect()).collect::<Vec<Vec<u64>>>();
        let mut units: Vec<_> = idx.meta.units.iter().collect();
        units.sort();
        let mut mults: Vec<_> = idx.meta.mults.iter().map(|(c, m)| (c, m.to_bits())).collect();
        mults.sort();
        let mut fmtu: Vec<_> = idx.meta.fmtu.iter().collect();
        fmtu.sort();
        format!(
            "{:?}\n{units:?} {mults:?} {fmtu:?}\nskipped {} cut off {:?} records {}\n{:?}\n{:?}\n{:?}",
            idx.fmts,
            idx.skipped,
            idx.cut_off,
            idx.records,
            idx.segs.iter().map(|s| s.iter().flat_map(|g| g.offs.iter()).collect()).collect::<Vec<Vec<usize>>>(),
            bits(&idx.segs.iter().map(|s| s.iter().flat_map(|g| g.times.iter().copied()).collect()).collect()),
            idx.span.range().map(|(a, b, c)| (a.to_bits(), b.to_bits(), c)),
        )
    }

    /// Check the parallel index against the sequential one, for chunk sizes from tiny (a
    /// chunk inside one record) to larger than the log, and few or many prefix starts.
    fn check(data: &[u8], what: &str) {
        let chunks = [1, 2, 7, 13, 50, 89, 97, 256, 1000, 4096, data.len() + 1];
        assert_eq!(check_with(data, what, &chunks), 0, "{what}: fell back");
    }

    /// Returns how many of the runs fell back to the sequential index.
    fn check_with(data: &[u8], what: &str, chunks: &[usize]) -> usize {
        let keep = |n: &str| n != "SKIP";
        let want = summary(index_seq(data, keep));
        let mut fell_back = 0;
        for &chunk in chunks {
            for prefix in [1, 3, 256] {
                // The first pass counts every byte once (a mapped file's progress).
                let pr = crate::Progress::default();
                pr.start(data.len() as u64);
                match index_par(data, &keep, chunk, prefix, Some(&pr)) {
                    Some(idx) => assert_eq!(summary(idx), want, "{what}: chunk {chunk}, prefix {prefix}"),
                    None => fell_back += 1,
                }
                let n = data.len() as u64;
                assert_eq!(pr.done.load(std::sync::atomic::Ordering::Relaxed), n, "{what}: chunk {chunk}");
            }
        }
        fell_back
    }

    /// A small log: FMTs at the start and mid-way, units, a type without a timestamp, one
    /// left out, and times out of order.
    fn sample() -> Vec<u8> {
        let mut d = Vec::new();
        d.extend(fmt_rec(129, 3 + 8 + 4 + 1, "TST", "QfB", "TimeUS,V,I"));
        d.extend(fmt_rec(130, 3 + 2, "NOT", "h", "V"));
        d.extend(fmt_rec(131, 3 + 1 + 64, "UNIT", "BZ", "Id,Label"));
        d.extend(fmt_rec(132, 3 + 8 + 4, "SKIP", "Qf", "TimeUS,V"));
        let mut u = vec![b'd'];
        u.extend(b"deg".iter().chain([0u8; 61].iter()));
        d.extend(rec(131, &u));
        for r in 0..120u64 {
            // A step back in time, and a zero time.
            let t = match r {
                50 => 1_000,
                70 => 0,
                _ => 1_000_000 + r * 20_000,
            };
            let mut b = t.to_le_bytes().to_vec();
            b.extend((r as f32).to_le_bytes());
            b.push((r % 3) as u8);
            d.extend(rec(129, &b));
            d.extend(rec(130, &(r as i16).to_le_bytes()));
            if r % 5 == 0 {
                let mut b = t.to_le_bytes().to_vec();
                b.extend(1f32.to_le_bytes());
                d.extend(rec(132, &b));
            }
            if r == 60 {
                d.extend(fmt_rec(133, 3 + 8, "LATE", "Q", "TimeUS"));
            }
            if r > 60 {
                d.extend(rec(133, &(r * 7).to_le_bytes()));
            }
        }
        d
    }

    #[test]
    fn parallel_matches_sequential() {
        let d = sample();
        check(&d, "clean");
        // Cut short mid-record.
        check(&d[..d.len() - 5], "truncated");
        // Garbage between records, and a header-like run.
        let mut g = d.clone();
        g.splice(500..500, [0xA3, 0x95, 0xA3, 0x95, 129, 1, 2, 3]);
        g.splice(3000..3000, [0u8; 37]);
        check(&g, "garbage");
    }

    /// Random corruption: bytes flipped, dropped and inserted, many times over.
    #[test]
    fn parallel_matches_sequential_when_corrupt() {
        let base = sample();
        let mut s = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |m: usize| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % m as u64) as usize
        };
        let (mut fell_back, mut runs) = (0, 0);
        for case in 0..100 {
            let mut d = base.clone();
            for _ in 0..1 + rnd(20) {
                let p = rnd(d.len());
                match rnd(4) {
                    0 => d[p] = rnd(256) as u8,
                    1 => {
                        d.remove(p);
                    }
                    2 => d.insert(p, [0xA3, 0x95, 128, 129, 130][rnd(5)]),
                    _ => d[p] = 0xA3,
                }
            }
            fell_back += check_with(&d, &format!("corrupt case {case}"), &[31, 97, 1000]);
            runs += 9;
        }
        // Corrupt formats make some runs give up, rightly; most must not.
        assert!(fell_back * 5 < runs, "fell back in {fell_back} of {runs} runs");
    }

    /// A false FMT inside another record's bytes, defining a type before its real FMT:
    /// the parallel index must notice and give up, not use it.
    #[test]
    fn false_format_falls_back() {
        let mut d = Vec::new();
        d.extend(fmt_rec(129, 3 + 104, "BLOB", "QNNZ", "TimeUS,A,B,C"));
        // A BLOB whose body holds an FMT defining 130 with a wrong length.
        let fake = fmt_rec(130, 3 + 2, "TWO", "h", "V");
        let mut body = 5u64.to_le_bytes().to_vec();
        body.extend(&fake);
        body.resize(104, 0);
        d.extend(rec(129, &body));
        d.extend(fmt_rec(130, 3 + 4, "TWO", "i", "V"));
        for r in 0..50i32 {
            d.extend(rec(130, &r.to_le_bytes()));
        }
        let keep = |_: &str| true;
        assert!(index_par(&d, &keep, 64, 4, None).is_none());
        let idx = index(&d, keep, None);
        assert_eq!(idx.segs[130].iter().map(Seg::len).sum::<usize>(), 50);
    }

    /// The test logs, and more real logs when `STRAKE_SAMPLE_LOGS` names a folder of them
    /// (`cargo test -p dataflash --release sample_logs`): the parallel pass finds what the
    /// sequential one does, without falling back.
    #[test]
    fn sample_logs() {
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs")];
        dirs.extend(std::env::var_os("STRAKE_SAMPLE_LOGS").map(Into::into));
        let mut seen = 0;
        for p in dirs.iter().flat_map(|d| std::fs::read_dir(d).unwrap()).map(|e| e.unwrap().path()) {
            if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bin")) {
                continue;
            }
            seen += 1;
            let data = std::fs::read(&p).unwrap();
            let keep = |_: &str| true;
            let want = summary(index_seq(&data, keep));
            let got = index_par(&data, &keep, (data.len() / 96).max(1 << 16), PREFIX, None);
            assert!(got.is_some(), "{}: fell back", p.display());
            assert!(summary(got.unwrap()) == want, "{}: differs", p.display());
            eprintln!("{}: same", p.display());
        }
        assert!(seen >= 3, "the test logs: {dirs:?}");
    }
}
