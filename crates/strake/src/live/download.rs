//! Downloading the vehicle's DataFlash logs over a live link, as ArduPilot serves them
//! (`AP_Logger_MAVLinkLogTransfer.cpp`): LOG_REQUEST_LIST is answered with a LOG_ENTRY per
//! log, and LOG_REQUEST_DATA with a stream of LOG_DATA, 90 bytes each, from an offset.
//!
//! What the firmware does, and how this works with it:
//! - While it is sending, it silently drops another LOG_REQUEST_DATA from the same link.
//!   Every request here is sent after a LOG_REQUEST_END, so a re-request is never lost to a
//!   stream still running (or one the vehicle thinks is).
//! - Each LOG_DATA carries its offset, so a lost one is a hole, not a shift. The whole log
//!   is asked for at once, each block is written where it belongs, and once the stream
//!   goes quiet the holes are asked for again, nearby ones together.
//! - The log's size comes from its LOG_ENTRY, so a lost last packet costs nothing; a short
//!   packet (the log ending sooner than its entry said) ends it there.
//! - "Quiet" is measured against the link's own pace, so a fast USB link refills holes at
//!   once and a slow radio isn't hurried into re-asking for what is still on its way.
//! - It sends only while the vehicle is disarmed (and it needs no heartbeat from us: the
//!   3 s heartbeat check is of its own heartbeats on the link).
//! - A download stopped part way (cancelled, or the link cut) keeps what it has beside the
//!   destination (`.part`, and `.part.blocks` for which blocks those are): asked for again,
//!   it goes on from there.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const LOG_REQUEST_LIST: u32 = 117;
pub const LOG_ENTRY: u32 = 118;
pub const LOG_REQUEST_DATA: u32 = 119;
pub const LOG_DATA: u32 = 120;
pub const LOG_REQUEST_END: u32 = 122;

/// LOG_DATA's payload: 90 bytes of the log each.
const BLOCK: u64 = 90;
/// Holes closer than this many blocks are asked for in one request (sending a few blocks
/// again costs less than another round trip).
const MERGE: u64 = 32;
/// Requests in a row that bring nothing new before the download is given up.
const TRIES: u32 = 8;
/// How long to wait for the first answer to a request (a radio's round trip, an SD card
/// opening the log).
const FIRST_WAIT: Duration = Duration::from_millis(2000);
/// The shortest and longest a stream may go quiet before it is taken to have ended.
const QUIET_MIN: Duration = Duration::from_millis(250);
const QUIET_MAX: Duration = Duration::from_millis(3000);
/// How often what has arrived is written to disk (and which blocks, for resuming).
const SAVE_EVERY: Duration = Duration::from_secs(2);

/// A log on the vehicle, from its LOG_ENTRY.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogEntry {
    pub id: u16,
    /// Unix seconds, or 0 if the vehicle didn't know the time.
    pub time_utc: u32,
    pub size: u32,
}

/// Where a download stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Queued,
    /// Bytes of the log received, and how fast, in bytes a second.
    Running {
        done: u64,
        rate: f64,
    },
    Done(PathBuf),
    Failed(String),
    /// Cancelled; what came is kept, to go on from.
    Stopped,
}

/// One log to download, and where to.
#[derive(Clone, Debug)]
pub struct Job {
    pub entry: LogEntry,
    pub path: PathBuf,
    pub status: Status,
}

/// What the app and the link's thread share: the list of the vehicle's logs, the
/// downloads, and what the app asks for.
#[derive(Default, Debug)]
pub struct Downloads {
    /// The vehicle's logs, once listed.
    pub entries: Option<Vec<LogEntry>>,
    pub listing: bool,
    /// The app asks for the list (again).
    pub want_list: bool,
    /// Why the list is incomplete or missing.
    pub list_note: Option<String>,
    pub jobs: Vec<Job>,
    /// The app asks to stop the download under way (and those queued).
    pub cancel: bool,
    /// The vehicle is armed: it sends no logs then.
    pub armed: bool,
}

impl Downloads {
    /// A download is queued or under way.
    pub fn busy(&self) -> bool {
        self.listing || self.jobs.iter().any(|j| matches!(j.status, Status::Queued | Status::Running { .. }))
    }
}

/// A request for the vehicle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    List { start: u16, end: u16 },
    Data { id: u16, ofs: u32, count: u32 },
    End,
}

impl Request {
    /// The message id, and its payload in wire order (by field size, then as declared),
    /// to `target` (system, component).
    pub fn payload(self, target: (u8, u8)) -> (u32, Vec<u8>) {
        let (ts, tc) = target;
        match self {
            // start, end (u16); target_system, target_component
            Request::List { start, end } => {
                let mut p = Vec::with_capacity(6);
                p.extend(start.to_le_bytes());
                p.extend(end.to_le_bytes());
                p.extend([ts, tc]);
                (LOG_REQUEST_LIST, p)
            }
            // ofs, count (u32); id (u16); target_system, target_component
            Request::Data { id, ofs, count } => {
                let mut p = Vec::with_capacity(12);
                p.extend(ofs.to_le_bytes());
                p.extend(count.to_le_bytes());
                p.extend(id.to_le_bytes());
                p.extend([ts, tc]);
                (LOG_REQUEST_DATA, p)
            }
            Request::End => (LOG_REQUEST_END, vec![ts, tc]),
        }
    }
}

/// MAVLink 2 cuts trailing zeros from a payload: a byte past its end is 0.
fn byte(p: &[u8], i: usize) -> u8 {
    p.get(i).copied().unwrap_or(0)
}
fn u16_at(p: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([byte(p, i), byte(p, i + 1)])
}
fn u32_at(p: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([byte(p, i), byte(p, i + 1), byte(p, i + 2), byte(p, i + 3)])
}

/// A LOG_ENTRY's payload: the entry, the number of logs and the highest log number.
/// Wire order: time_utc, size (u32); id, num_logs, last_log_num (u16).
pub fn parse_entry(p: &[u8]) -> (LogEntry, u16, u16) {
    let e = LogEntry { id: u16_at(p, 8), time_utc: u32_at(p, 0), size: u32_at(p, 4) };
    (e, u16_at(p, 10), u16_at(p, 12))
}

/// A LOG_DATA's payload: log id, offset, and its bytes (`count` of the 90).
/// Wire order: ofs (u32); id (u16); count (u8); data (90 × u8).
pub fn parse_data(p: &[u8]) -> (u16, u32, Vec<u8>) {
    let count = (byte(p, 6) as usize).min(BLOCK as usize);
    let data = (0..count).map(|i| byte(p, 7 + i)).collect();
    (u16_at(p, 4), u32_at(p, 0), data)
}

/// The file a download is written to until it is complete, and the list of which of its
/// blocks have arrived.
pub fn part_paths(path: &Path) -> (PathBuf, PathBuf) {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let mut blocks = part.clone();
    blocks.push(".blocks");
    (PathBuf::from(part), PathBuf::from(blocks))
}

/// A file name for a log: its start in local time, as Mission Planner names them
/// (`2026-12-19 12-27-17.bin`), or its number when the vehicle had no time.
pub fn file_name(e: &LogEntry) -> String {
    if e.time_utc == 0 {
        return format!("log {}.bin", e.id);
    }
    let t = e.time_utc as i64;
    let ts = jiff::Timestamp::from_second(t).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let offset = jiff::tz::TimeZone::try_system().map_or(0, |tz| tz.to_offset(ts).seconds() as i64);
    let local = t + offset;
    let (y, m, d) = crate::util::civil_from_days(local.div_euclid(86_400));
    let s = local.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02} {:02}-{:02}-{:02}.bin", s / 3600, s / 60 % 60, s % 60)
}

/// `path`, or `name (2).bin` and on if it is taken.
pub fn free_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let dir = path.parent().unwrap_or(Path::new("."));
    (2..).map(|k| dir.join(format!("{stem} ({k}){ext}"))).find(|p| !p.exists()).expect("a free name")
}

/// The listing under way.
struct Listing {
    got: std::collections::BTreeMap<u16, LogEntry>,
    /// The number of logs, and the highest log number, once an entry has said.
    total: Option<(u16, u16)>,
    last_rx: Instant,
    sent: Instant,
    tries: u32,
}

/// The download under way.
struct Fetch {
    job: usize,
    id: u16,
    size: u64,
    file: std::fs::File,
    part: PathBuf,
    blocks_path: PathBuf,
    /// Which 90-byte blocks have arrived, a bit each.
    have: Vec<u64>,
    got: u64,
    /// Arrived bytes not yet written: where they start, and them (one contiguous run).
    pending: (u64, Vec<u8>),
    /// Whether a request has been sent yet.
    requested: bool,
    /// The request answering now: sent when, and whether anything has come since.
    sent: Instant,
    answered: bool,
    last_rx: Instant,
    /// The time between packets, smoothed: the link's pace.
    gap: f64,
    /// Requests in a row that brought nothing new, and blocks had when the last was sent.
    tries: u32,
    got_at_request: u64,
    saved: Instant,
    /// For the rate: blocks a moment ago, and when.
    rate_mark: (Instant, u64),
    rate: f64,
}

impl Fetch {
    fn blocks(&self) -> u64 {
        self.size.div_ceil(BLOCK)
    }

    fn has(&self, b: u64) -> bool {
        self.have.get((b / 64) as usize).is_some_and(|w| w & (1 << (b % 64)) != 0)
    }

    fn mark(&mut self, b: u64) -> bool {
        let w = (b / 64) as usize;
        if w >= self.have.len() {
            self.have.resize(w + 1, 0);
        }
        let new = self.have[w] & (1 << (b % 64)) == 0;
        self.have[w] |= 1 << (b % 64);
        new
    }

    /// Write the bytes waiting.
    fn flush(&mut self) -> std::io::Result<()> {
        let (at, buf) = &mut self.pending;
        if !buf.is_empty() {
            self.file.seek(SeekFrom::Start(*at))?;
            self.file.write_all(buf)?;
            buf.clear();
        }
        Ok(())
    }

    /// Write what has come, and which blocks it is, so a stopped download can go on.
    fn save(&mut self) -> std::io::Result<()> {
        self.flush()?;
        self.file.flush()?;
        let bytes: Vec<u8> = self.have.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut out = (self.size).to_le_bytes().to_vec();
        out.extend(bytes);
        std::fs::write(&self.blocks_path, out)
    }

    /// The next stretch to ask for: from the first missing block to the last missing one
    /// within [`MERGE`] blocks of another, as (offset, count).
    fn next_request(&self) -> Option<(u32, u32)> {
        let n = self.blocks();
        let first = (0..n).find(|&b| !self.has(b))?;
        let mut last = first;
        let mut b = first + 1;
        while b < n && b - last <= MERGE {
            if !self.has(b) {
                last = b;
            }
            b += 1;
        }
        let ofs = first * BLOCK;
        let end = ((last + 1) * BLOCK).min(self.size);
        Some((ofs as u32, (end - ofs) as u32))
    }

    /// How long the stream may go quiet before it is taken to have ended: ten packets'
    /// time at the link's pace, within limits.
    fn quiet(&self) -> Duration {
        Duration::from_secs_f64(self.gap * 10.0).clamp(QUIET_MIN, QUIET_MAX)
    }
}

/// The downloading, on the link's thread: frames in ([`Engine::on_frame`]), requests out
/// ([`Engine::step`]).
#[derive(Default)]
pub struct Engine {
    list: Option<Listing>,
    fetch: Option<Fetch>,
    /// A request was sent since the last End: the vehicle may still be sending.
    open: bool,
}

impl Engine {
    /// A LOG_ENTRY or LOG_DATA payload from the vehicle.
    pub fn on_frame(&mut self, msgid: u32, p: &[u8], now: Instant) {
        match msgid {
            LOG_ENTRY => {
                let Some(l) = &mut self.list else { return };
                let (e, num, last) = parse_entry(p);
                l.last_rx = now;
                l.total = Some((num, last));
                if num > 0 && e.id > 0 {
                    l.got.insert(e.id, e);
                }
            }
            LOG_DATA => {
                let Some(f) = &mut self.fetch else { return };
                let (id, ofs, data) = parse_data(p);
                if id != f.id || !(ofs as u64).is_multiple_of(BLOCK) {
                    return;
                }
                let (ofs, n) = (ofs as u64, data.len() as u64);
                // The log ends sooner than its entry said: here.
                if n < BLOCK && ofs + n < f.size {
                    f.size = ofs + n;
                    let keep = f.blocks();
                    f.got = (0..keep).filter(|&b| f.has(b)).count() as u64;
                }
                if n == 0 {
                    return;
                }
                // (or later than it said: it grows)
                f.size = f.size.max(ofs + n);
                let dt = now.duration_since(f.last_rx).as_secs_f64();
                if f.answered {
                    f.gap = 0.9 * f.gap + 0.1 * dt.min(1.0);
                }
                f.answered = true;
                f.last_rx = now;
                if !f.mark(ofs / BLOCK) {
                    return;
                }
                f.got += 1;
                let (at, buf) = &mut f.pending;
                if buf.is_empty() || *at + buf.len() as u64 != ofs || buf.len() >= 1 << 20 {
                    // Not following on: what waits is written first (an error shows at the
                    // next save).
                    let _ = f.flush();
                    f.pending.0 = ofs;
                }
                f.pending.1.extend_from_slice(&data);
            }
            _ => {}
        }
    }

    /// What to send now, given the shared state (which it updates: the list, each job's
    /// progress). `vehicle`: whether there is one to ask.
    pub fn step(&mut self, sh: &mut Downloads, now: Instant, vehicle: bool) -> Vec<Request> {
        let mut out = Vec::new();
        if sh.cancel {
            sh.cancel = false;
            if let Some(mut f) = self.fetch.take() {
                let _ = f.save();
                sh.jobs[f.job].status = Status::Stopped;
            }
            for j in &mut sh.jobs {
                if j.status == Status::Queued {
                    j.status = Status::Stopped;
                }
            }
            if self.list.take().is_some() {
                sh.listing = false;
            }
            sh.want_list = false;
            if self.open {
                self.open = false;
                out.push(Request::End);
            }
            return out;
        }
        if !vehicle || sh.armed {
            return out;
        }
        self.step_list(sh, now, &mut out);
        if self.list.is_none() {
            self.step_fetch(sh, now, &mut out);
        }
        // Nothing left to do: the vehicle back to normal.
        if self.list.is_none() && self.fetch.is_none() && self.open && out.is_empty() {
            self.open = false;
            out.push(Request::End);
        }
        out
    }

    fn ask(&mut self, r: Request, out: &mut Vec<Request>) {
        // An End first: a request while the vehicle is (or thinks it is) sending is dropped.
        if self.open {
            out.push(Request::End);
        }
        out.push(r);
        self.open = true;
    }

    fn step_list(&mut self, sh: &mut Downloads, now: Instant, out: &mut Vec<Request>) {
        if sh.want_list && self.fetch.is_none() {
            sh.want_list = false;
            sh.listing = true;
            sh.list_note = None;
            let l = Listing { got: Default::default(), total: None, last_rx: now, sent: now, tries: 0 };
            self.list = Some(l);
            self.ask(Request::List { start: 0, end: u16::MAX }, out);
            return;
        }
        let Some(l) = &mut self.list else { return };
        let done = match l.total {
            Some((0, _)) => true,
            Some((num, _)) => l.got.len() >= num as usize,
            None => false,
        };
        let quiet = now.duration_since(l.last_rx.max(l.sent)) > Duration::from_millis(800);
        if !done && !quiet {
            return;
        }
        if !done && l.tries < 5 {
            // Entries lost: ask for the first run of them again.
            l.tries += 1;
            l.sent = now;
            let last = l.total.map_or(u16::MAX, |t| t.1);
            let missing = (1..=last).find(|i| !l.got.contains_key(i));
            let r = match (l.total, missing) {
                (None, _) | (_, None) => Request::List { start: 0, end: u16::MAX },
                (Some(_), Some(a)) => {
                    let b = (a..=last).take_while(|i| !l.got.contains_key(i)).last().unwrap_or(a);
                    Request::List { start: a, end: b }
                }
            };
            self.ask(r, out);
            return;
        }
        let l = self.list.take().expect("listing");
        sh.listing = false;
        sh.list_note = match (done, l.total) {
            (true, _) => None,
            (false, None) => Some("The vehicle didn't answer: is it ArduPilot, and disarmed?".into()),
            (false, Some((num, _))) => Some(format!("{} of {num} logs listed: the link lost the rest", l.got.len())),
        };
        if done || !l.got.is_empty() {
            sh.entries = Some(l.got.into_values().collect());
        }
    }

    fn step_fetch(&mut self, sh: &mut Downloads, now: Instant, out: &mut Vec<Request>) {
        if self.fetch.is_none() {
            let Some(i) = sh.jobs.iter().position(|j| j.status == Status::Queued) else { return };
            match start(&sh.jobs[i], i, now) {
                Ok(f) => self.fetch = Some(f),
                Err(e) => {
                    sh.jobs[i].status = Status::Failed(e);
                    return;
                }
            }
        }
        let f = self.fetch.as_mut().expect("a fetch");
        // Progress, a few times a second.
        let since = now.duration_since(f.rate_mark.0);
        if since >= Duration::from_millis(500) {
            let bytes = (f.got - f.rate_mark.1) as f64 * BLOCK as f64;
            let r = bytes / since.as_secs_f64();
            f.rate = if f.rate == 0.0 { r } else { 0.5 * f.rate + 0.5 * r };
            f.rate_mark = (now, f.got);
        }
        sh.jobs[f.job].status = Status::Running { done: (f.got * BLOCK).min(f.size), rate: f.rate };
        if now.duration_since(f.saved) >= SAVE_EVERY {
            f.saved = now;
            if let Err(e) = f.save() {
                let job = f.job;
                self.fetch = None;
                sh.jobs[job].status = Status::Failed(format!("can't write the download: {e}"));
                return;
            }
        }
        if f.got >= f.blocks() {
            let f = self.fetch.take().expect("a fetch");
            let job = f.job;
            sh.jobs[job].status = match finish(f, &sh.jobs[job].path) {
                Ok(p) => Status::Done(p),
                Err(e) => Status::Failed(e),
            };
            return;
        }
        let wait = if f.answered { f.quiet() } else { FIRST_WAIT };
        let idle = now.duration_since(if f.answered { f.last_rx } else { f.sent });
        if f.requested && idle < wait {
            return;
        }
        // The stream has ended (or stalled): ask for what is missing.
        if !f.requested {
        } else if f.got == f.got_at_request {
            f.tries += 1;
        } else {
            f.tries = 0;
        }
        if f.tries > TRIES {
            let mut f = self.fetch.take().expect("a fetch");
            let _ = f.save();
            sh.jobs[f.job].status =
                Status::Failed("the vehicle stopped sending (download again to go on from here)".into());
            return;
        }
        let Some((ofs, count)) = f.next_request() else { return };
        f.got_at_request = f.got;
        f.requested = true;
        f.sent = now;
        f.answered = false;
        let id = f.id;
        self.ask(Request::Data { id, ofs, count }, out);
    }

    /// The link ended: what came is kept, to go on from.
    pub fn stop(&mut self, sh: &mut Downloads, why: &str) {
        if let Some(mut f) = self.fetch.take() {
            let _ = f.save();
            sh.jobs[f.job].status = Status::Failed(format!("{why} (download again to go on from here)"));
        }
        for j in &mut sh.jobs {
            if j.status == Status::Queued {
                j.status = Status::Failed(why.to_string());
            }
        }
        if self.list.take().is_some() {
            sh.listing = false;
        }
    }
}

/// Start (or go on with) downloading job `job`.
fn start(j: &Job, job: usize, now: Instant) -> Result<Fetch, String> {
    let (part, blocks_path) = part_paths(&j.path);
    if let Some(dir) = j.path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let size = j.entry.size as u64;
    // What an earlier attempt left: its blocks, if it was of a log this size.
    let mut have = Vec::new();
    if let (Ok(b), true) = (std::fs::read(&blocks_path), part.exists()) {
        if b.len() >= 8 && u64::from_le_bytes(b[..8].try_into().unwrap()) == size {
            have = b[8..].as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).collect();
        }
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(have.is_empty())
        .open(&part)
        .map_err(|e| format!("{}: {e}", part.display()))?;
    let mut f = Fetch {
        job,
        id: j.entry.id,
        size,
        file,
        part,
        blocks_path,
        have,
        got: 0,
        pending: (0, Vec::new()),
        requested: false,
        sent: now,
        answered: false,
        last_rx: now,
        gap: 0.01,
        tries: 0,
        got_at_request: 0,
        saved: now,
        rate_mark: (now, 0),
        rate: 0.0,
    };
    f.got = (0..f.blocks()).filter(|&b| f.has(b)).count() as u64;
    f.rate_mark.1 = f.got;
    Ok(f)
}

/// A complete download: cut to its size and moved into place (a free name if its own is
/// taken meanwhile). Its blocks list goes.
fn finish(mut f: Fetch, path: &Path) -> Result<PathBuf, String> {
    let err = |e: std::io::Error| format!("can't write the download: {e}");
    f.flush().map_err(err)?;
    f.file.set_len(f.size).map_err(err)?;
    f.file.sync_all().map_err(err)?;
    drop(f.file);
    let to = free_path(path);
    std::fs::rename(&f.part, &to).map_err(err)?;
    let _ = std::fs::remove_file(&f.blocks_path);
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The firmware's side, as AP_Logger_MAVLinkLogTransfer.cpp has it: a request while
    /// sending is dropped; a stream sends `per_tick` packets a tick from its offset until
    /// its count or the log ends (a short packet then), or an End.
    struct Vehicle {
        logs: Vec<(LogEntry, Vec<u8>)>,
        sending: Option<(u16, u64, u64)>,
        listing: Option<(u16, u16)>,
        per_tick: usize,
        /// Packets lost: every n-th, and all of them for a stretch of ticks (the link out).
        lose_every: u64,
        lose_burst: std::ops::Range<u64>,
        sent: u64,
        ticks: u64,
    }

    impl Vehicle {
        fn handle(&mut self, r: Request) {
            match r {
                Request::End => {
                    self.sending = None;
                    self.listing = None;
                }
                Request::List { start, end } if self.sending.is_none() && self.listing.is_none() => {
                    let n = self.logs.len() as u16;
                    self.listing = Some((start.max(1), end.min(n)));
                }
                Request::Data { id, ofs, count } if self.sending.is_none() => {
                    let Some((_, data)) = self.logs.iter().find(|(e, _)| e.id == id) else { return };
                    let left = (data.len() as u64).saturating_sub(ofs as u64).min(count as u64);
                    self.sending = Some((id, ofs as u64, left));
                }
                _ => {}
            }
        }

        /// The frames of one tick: (msgid, payload).
        fn tick(&mut self) -> Vec<(u32, Vec<u8>)> {
            let mut out = Vec::new();
            self.ticks += 1;
            if let Some((next, last)) = &mut self.listing {
                let n = self.logs.len() as u16;
                let (e, _) = self.logs[(*next - 1) as usize];
                let mut p = Vec::new();
                p.extend(e.time_utc.to_le_bytes());
                p.extend(e.size.to_le_bytes());
                p.extend(e.id.to_le_bytes());
                p.extend(n.to_le_bytes());
                p.extend(n.to_le_bytes());
                self.sent += 1;
                if !self.sent.is_multiple_of(self.lose_every) {
                    out.push((LOG_ENTRY, p));
                }
                if *next >= *last {
                    self.listing = None;
                } else {
                    *next += 1;
                }
            }
            for _ in 0..self.per_tick {
                let Some((id, ofs, left)) = &mut self.sending else { break };
                let data = &self.logs.iter().find(|(e, _)| e.id == *id).unwrap().1;
                let n = (*left).min(BLOCK) as usize;
                let at = *ofs as usize;
                let mut p = Vec::new();
                p.extend((*ofs as u32).to_le_bytes());
                p.extend(id.to_le_bytes());
                p.push(n as u8);
                p.extend(&data[at..at + n]);
                p.resize(7 + 90, 0);
                // MAVLink 2 cuts trailing zeros.
                while p.len() > 1 && p.last() == Some(&0) {
                    p.pop();
                }
                self.sent += 1;
                let lost = self.sent.is_multiple_of(self.lose_every) || self.lose_burst.contains(&self.ticks);
                if !lost {
                    out.push((LOG_DATA, p));
                }
                *ofs += n as u64;
                *left -= n as u64;
                if n < BLOCK as usize || *left == 0 {
                    self.sending = None;
                }
            }
            out
        }
    }

    fn log_bytes(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                // Some zero runs, as logs have.
                if (x >> 40).is_multiple_of(7) {
                    0
                } else {
                    (x >> 56) as u8
                }
            })
            .collect()
    }

    /// Run the engine against the vehicle for at most `secs` of simulated time, 10 ms a tick.
    fn run(e: &mut Engine, sh: &mut Downloads, v: &mut Vehicle, secs: f64) {
        let mut now = Instant::now();
        for _ in 0..(secs * 100.0) as usize {
            for r in e.step(sh, now, true) {
                v.handle(r);
            }
            for (id, p) in v.tick() {
                e.on_frame(id, &p, now);
            }
            if !sh.busy() && e.list.is_none() && e.fetch.is_none() {
                break;
            }
            now += Duration::from_millis(10);
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("strake-dl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn vehicle(sizes: &[usize]) -> Vehicle {
        let logs = sizes
            .iter()
            .enumerate()
            .map(|(i, &n)| {
                let e = LogEntry { id: i as u16 + 1, time_utc: 1_766_000_000 + i as u32, size: n as u32 };
                (e, log_bytes(n, i as u64 + 7))
            })
            .collect();
        Vehicle {
            logs,
            sending: None,
            listing: None,
            per_tick: 40,
            lose_every: u64::MAX,
            lose_burst: 0..0,
            sent: 0,
            ticks: 0,
        }
    }

    /// Lists, then downloads every log exactly, over a link that loses every 37th packet and
    /// is out for a second and a half part way, with sizes on and off the 90-byte blocks.
    #[test]
    fn lists_and_downloads_exactly_over_a_lossy_link() {
        let d = dir("lossy");
        let mut v = vehicle(&[900, 123_457, 0, 90 * 1000]);
        v.lose_every = 37;
        v.lose_burst = 120..270;
        let (mut e, mut sh) = (Engine::default(), Downloads { want_list: true, ..Default::default() });
        run(&mut e, &mut sh, &mut v, 30.0);
        let entries = sh.entries.clone().expect("listed");
        assert_eq!(entries.len(), 4, "{:?}", sh.list_note);
        for en in &entries {
            sh.jobs.push(Job { entry: *en, path: d.join(file_name(en)), status: Status::Queued });
        }
        run(&mut e, &mut sh, &mut v, 120.0);
        for (j, (_, want)) in sh.jobs.iter().zip(&v.logs) {
            let Status::Done(p) = &j.status else { panic!("{:?}", j.status) };
            assert!(std::fs::read(p).unwrap() == *want, "log {} exact", j.entry.id);
            assert!(!part_paths(&j.path).0.exists() && !part_paths(&j.path).1.exists(), "no leftovers");
        }
        assert_eq!(v.sending, None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Stopped part way, the download goes on from what it has: the blocks already there
    /// aren't asked for again.
    #[test]
    fn a_stopped_download_goes_on_from_where_it_was() {
        let d = dir("resume");
        let mut v = vehicle(&[90 * 5000 + 17]);
        v.per_tick = 10;
        let entry = v.logs[0].0;
        let path = d.join("x.bin");
        let mut sh = Downloads::default();
        sh.jobs.push(Job { entry, path: path.clone(), status: Status::Queued });
        let mut e = Engine::default();
        run(&mut e, &mut sh, &mut v, 2.5);
        assert!(matches!(sh.jobs[0].status, Status::Running { .. }), "{:?}", sh.jobs[0].status);
        sh.cancel = true;
        for r in e.step(&mut sh, Instant::now(), true) {
            v.handle(r);
        }
        assert_eq!(sh.jobs[0].status, Status::Stopped);
        assert_eq!(v.sending, None, "an End stopped the stream");
        assert!(part_paths(&path).0.exists() && part_paths(&path).1.exists());
        // Again, with a new engine (as after reconnecting).
        let sent_before = v.sent;
        sh.jobs[0].status = Status::Queued;
        let mut e = Engine::default();
        run(&mut e, &mut sh, &mut v, 60.0);
        assert!(matches!(&sh.jobs[0].status, Status::Done(p) if std::fs::read(p).unwrap() == v.logs[0].1));
        let blocks = (90 * 5000 + 17) / 90 + 1;
        assert!(v.sent - sent_before < blocks as u64 * 3 / 4, "went on rather than starting over");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A vehicle that never answers: the download gives up, keeping nothing half-written
    /// under the log's name; an armed vehicle is asked nothing.
    #[test]
    fn gives_up_on_silence_and_waits_while_armed() {
        let d = dir("silent");
        let mut v = vehicle(&[9000]);
        let entry = v.logs[0].0;
        let mut sh = Downloads::default();
        sh.jobs.push(Job { entry, path: d.join("y.bin"), status: Status::Queued });
        sh.armed = true;
        let mut e = Engine::default();
        assert!(e.step(&mut sh, Instant::now(), true).is_empty(), "armed: nothing sent");
        sh.armed = false;
        v.lose_every = 1;
        run(&mut e, &mut sh, &mut v, 60.0);
        assert!(matches!(&sh.jobs[0].status, Status::Failed(m) if m.contains("stopped sending")));
        assert!(!d.join("y.bin").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn requests_encode_as_the_definitions_lay_them_out() {
        let d = tlog::Dialect::bundled();
        for r in [
            Request::List { start: 0, end: 0xFFFF },
            Request::Data { id: 3, ofs: 900, count: 0xFFFF_FFFF },
            Request::End,
        ] {
            let (id, p) = r.payload((1, 1));
            let frame = tlog::encode(d, id, 200, 155, 0, &p).expect("known message");
            // Read back through the tlog decoder: the fields land by name.
            let mut data = 1_766_000_000_000_000u64.to_be_bytes().to_vec();
            data.extend(&frame);
            let log = tlog::parse(&data, d).unwrap();
            let t = log.messages.values().next().unwrap();
            let v = |f: &str| t.num(f).unwrap()[0];
            assert_eq!((v("target_system"), v("target_component")), (1.0, 1.0), "{}", t.name);
            match r {
                Request::List { start, end } => assert_eq!((v("start"), v("end")), (start as f64, end as f64)),
                Request::Data { id, ofs, count } => {
                    assert_eq!((v("id"), v("ofs"), v("count")), (id as f64, ofs as f64, count as f64))
                }
                Request::End => assert_eq!(t.name, "LOG_REQUEST_END"),
            }
        }
        assert_eq!(file_name(&LogEntry { id: 4, time_utc: 0, size: 1 }), "log 4.bin");
    }
}
