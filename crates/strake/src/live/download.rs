//! The vehicle's DataFlash logs over a live link, by MAVLink FTP (FILE_TRANSFER_PROTOCOL),
//! as ArduPilot serves it (`GCS_FTP.cpp`): the log folder listed, each log read in bursts,
//! and a log deleted on its own.
//!
//! What the firmware does, and how this works with it:
//! - The client picks the session number; the server keeps one open file per session, and
//!   ResetSessions closes the sessions of the sender. The first request of a connection is
//!   a ResetSessions, so a session left open by an earlier run doesn't refuse the next open.
//! - BurstReadFile sends the file from an offset, 239 bytes a packet, up to 2000 packets
//!   (the last flagged `burst_complete`), or to the end (a Nack, EndOfFile). Each packet
//!   carries its offset, so a lost one is a hole, not a shift: each block is written where
//!   it belongs, and the holes are asked for again once the burst has ended, a long run by
//!   another burst and a few blocks by ReadFile requests.
//! - The server answers requests in order from a queue of five: a few ReadFiles are sent at
//!   once, never more.
//! - A request sent again with the same sequence number is answered with the reply it had,
//!   so a lost reply costs a round trip, not a second action.
//! - Listing: ListDirectoryWithTime gives each file's size and time (its last change, the
//!   time LOG_ENTRY gave for a log); firmware without it answers UnknownCommand, and
//!   ListDirectory is used (no times). Logs are the `NNNNNNNN.BIN` files of the log folder,
//!   which depends on the board ([`LOG_DIRS`]). A board that logs to a flash chip rather
//!   than a filesystem has no log folder to list: its logs aren't reachable this way.
//! - The firmware serves files while armed too; Strake downloads and deletes only while the
//!   vehicle is disarmed, leaving the link to the flight otherwise (listing is allowed).
//! - "Quiet" is measured against the link's own pace, so a fast USB link refills holes at
//!   once and a slow radio isn't hurried into re-asking for what is still on its way.
//! - A download stopped part way (stopped, or the link cut) keeps what it has beside the
//!   destination (`.part`, and `.part.blocks` for which blocks those are): asked for again,
//!   it goes on from there. Stop and discard removes them.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const FILE_TRANSFER_PROTOCOL: u32 = 110;

/// Bytes of a file in one packet (the payload's data field).
const BLOCK: u64 = 239;
/// FTP opcodes (MAV_FTP_OPCODE), and ListDirectoryWithTime (16), newer than the bundled
/// definitions.
mod op {
    pub const TERMINATE: u8 = 1;
    pub const RESET: u8 = 2;
    pub const LIST: u8 = 3;
    pub const OPEN_RO: u8 = 4;
    pub const READ: u8 = 5;
    pub const REMOVE: u8 = 8;
    pub const BURST: u8 = 15;
    pub const LIST_TIMED: u8 = 16;
    pub const ACK: u8 = 128;
    pub const NAK: u8 = 129;
}
/// FTP error codes (MAV_FTP_ERR), the first byte of a Nack.
mod err {
    pub const FAIL: u8 = 1;
    pub const EOF: u8 = 6;
    pub const UNKNOWN_COMMAND: u8 = 7;
    pub const NOT_FOUND: u8 = 10;
}
/// The session this uses (the server keys sessions by sender as well, so another program's
/// session 0 is another session).
const SESSION: u8 = 0;
/// Where ArduPilot keeps its logs (`HAL_BOARD_LOG_DIRECTORY`): an SD card or flash
/// filesystem (ChibiOS boards), SITL, Linux boards, and others; tried in this order.
pub const LOG_DIRS: [&str; 5] = ["/APM/LOGS", "logs", "/var/lib/ardupilot/logs", "APM/logs", "/SDCARD/APM/LOGS"];
/// A run of this many missing blocks or more is asked for by a burst, a shorter one by
/// ReadFile requests.
const BURST_MIN: u64 = 16;
/// ReadFile requests out at once (the server queues five requests).
const READS: usize = 4;
/// Requests in a row that bring nothing new before the download is given up.
const TRIES: u32 = 8;
/// How long to wait for an answer to a request (a radio's round trip, an SD card opening
/// the file or reading a folder).
const ANSWER_WAIT: Duration = Duration::from_millis(1500);
/// The shortest and longest a burst may go quiet before it is taken to have ended.
const QUIET_MIN: Duration = Duration::from_millis(250);
const QUIET_MAX: Duration = Duration::from_millis(3000);
/// How often what has arrived is written to disk (and which blocks, for resuming).
const SAVE_EVERY: Duration = Duration::from_secs(2);

/// A log on the vehicle.
#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    /// Its number (`00000042.BIN` is 42).
    pub id: u16,
    /// Unix seconds (the file's last change), or 0 if not known.
    pub time_utc: u32,
    pub size: u32,
    /// Its path on the vehicle.
    pub path: String,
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
    /// Stopped; what came is kept, to go on from (unless discarded).
    Stopped,
}

/// One log to download, and where to.
#[derive(Clone, Debug)]
pub struct Job {
    pub entry: LogEntry,
    pub path: PathBuf,
    pub status: Status,
    /// Opened in the app once done (so it is opened once, dialog open or not).
    pub opened: bool,
}

impl Job {
    pub fn new(entry: LogEntry, path: PathBuf) -> Self {
        Job { entry, path, status: Status::Queued, opened: false }
    }
}

/// What the app and the link's thread share: the list of the vehicle's logs, the
/// downloads, and what the app asks for.
#[derive(Default, Debug)]
pub struct Downloads {
    /// The vehicle's logs, once listed, by number.
    pub entries: Option<Vec<LogEntry>>,
    /// The folder they are in.
    pub dir: Option<String>,
    pub listing: bool,
    /// The app asks for the list (again).
    pub want_list: bool,
    /// Why the list is incomplete or missing, or what a deletion did.
    pub list_note: Option<String>,
    pub jobs: Vec<Job>,
    /// The app asks to stop the downloads (true: and remove what they left).
    pub cancel: Option<bool>,
    /// Logs the app asks to delete from the vehicle, by number.
    pub delete: Vec<u16>,
    pub deleting: bool,
    /// The vehicle is armed: nothing is downloaded or deleted then.
    pub armed: bool,
}

impl Downloads {
    /// A download, listing or deletion is under way or waiting.
    pub fn busy(&self) -> bool {
        self.listing
            || self.deleting
            || !self.delete.is_empty()
            || self.jobs.iter().any(|j| matches!(j.status, Status::Queued | Status::Running { .. }))
    }
}

/// One FTP message's payload (the FILE_TRANSFER_PROTOCOL `payload` field).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Packet {
    pub seq: u16,
    pub session: u8,
    pub opcode: u8,
    pub req_opcode: u8,
    pub burst_complete: bool,
    pub offset: u32,
    /// Up to 239 bytes (its length is the `size` field).
    pub data: Vec<u8>,
}

impl Packet {
    fn new(opcode: u8, offset: u32, data: Vec<u8>) -> Self {
        Packet { opcode, offset, data, session: SESSION, ..Default::default() }
    }

    /// A request naming a path (sent with its NUL, as MAVProxy and Mission Planner do).
    fn path(opcode: u8, offset: u32, path: &str) -> Self {
        let mut d = path.as_bytes()[..path.len().min(BLOCK as usize - 1)].to_vec();
        d.push(0);
        Packet::new(opcode, offset, d)
    }

    /// The payload's 251 bytes: seq (u16), session, opcode, size, req_opcode,
    /// burst_complete, padding (u8), offset (u32), data.
    pub fn encode(&self) -> Vec<u8> {
        let n = self.data.len().min(BLOCK as usize);
        let mut p = Vec::with_capacity(251);
        p.extend(self.seq.to_le_bytes());
        p.extend([self.session, self.opcode, n as u8, self.req_opcode, self.burst_complete as u8, 0]);
        p.extend(self.offset.to_le_bytes());
        p.extend(&self.data[..n]);
        p.resize(251, 0);
        p
    }

    /// From a payload (MAVLink 2 cuts trailing zeros: a byte past the end is 0).
    pub fn decode(p: &[u8]) -> Self {
        let b = |i: usize| p.get(i).copied().unwrap_or(0);
        let size = (b(4) as usize).min(BLOCK as usize);
        Packet {
            seq: u16::from_le_bytes([b(0), b(1)]),
            session: b(2),
            opcode: b(3),
            req_opcode: b(5),
            burst_complete: b(6) != 0,
            offset: u32::from_le_bytes([b(8), b(9), b(10), b(11)]),
            data: (0..size).map(|i| b(12 + i)).collect(),
        }
    }

    /// A Nack's error code.
    fn error(&self) -> Option<u8> {
        (self.opcode == op::NAK).then(|| self.data.first().copied().unwrap_or(0))
    }
}

/// A request for the vehicle.
#[derive(Clone, Debug, PartialEq)]
pub struct Request(pub Packet);

impl Request {
    /// The message id, and its payload in wire order (target_network, target_system,
    /// target_component, payload), to `target` (system, component).
    pub fn payload(&self, target: (u8, u8)) -> (u32, Vec<u8>) {
        let mut p = vec![0, target.0, target.1];
        p.extend(self.0.encode());
        (FILE_TRANSFER_PROTOCOL, p)
    }
}

/// A FILE_TRANSFER_PROTOCOL payload addressed to `us` (system, component): its packet.
pub fn addressed_to(p: &[u8], us: (u8, u8)) -> Option<Packet> {
    (p.get(1) == Some(&us.0) && p.get(2) == Some(&us.1)).then(|| Packet::decode(p.get(3..).unwrap_or(&[])))
}

/// The logs in a listing's data: `F<name>\t<size>[\t<time>]` entries, NUL-separated, in
/// `dir`; and the number of entries of any kind (the next listing's offset counts them).
fn parse_listing(data: &[u8], dir: &str) -> (Vec<LogEntry>, u32) {
    let mut logs = Vec::new();
    let mut n = 0;
    for e in data.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        n += 1;
        let e = String::from_utf8_lossy(e);
        let Some(f) = e.strip_prefix('F') else { continue };
        let mut parts = f.split('\t');
        let (name, size, time) = (parts.next().unwrap_or(""), parts.next(), parts.next());
        let Some(stem) = name.strip_suffix(".BIN").or_else(|| name.strip_suffix(".bin")) else { continue };
        let (Ok(id), Some(Ok(size))) = (stem.parse::<u16>(), size.map(str::parse::<u32>)) else { continue };
        let time_utc = time.and_then(|t| t.parse().ok()).unwrap_or(0);
        let sep = if dir.ends_with('/') { "" } else { "/" };
        logs.push(LogEntry { id, time_utc, size, path: format!("{dir}{sep}{name}") });
    }
    (logs, n)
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

/// A file name for a log: its time in local time, as Mission Planner names them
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

/// A request waiting for its answer.
struct Waiting {
    pkt: Packet,
    sent: Instant,
    tries: u32,
}

impl Waiting {
    /// Whether `r` answers it (a reply's sequence number is the request's plus one).
    fn answered_by(&self, r: &Packet) -> bool {
        r.req_opcode == self.pkt.opcode && r.seq == self.pkt.seq.wrapping_add(1)
    }

    /// Unanswered for too long: sent again as it was (the server answers a repeat with the
    /// reply it had). False once tried too often.
    fn retry(&mut self, now: Instant, out: &mut Vec<Request>) -> bool {
        if now.duration_since(self.sent) < ANSWER_WAIT {
            return true;
        }
        self.tries += 1;
        if self.tries > TRIES {
            return false;
        }
        self.sent = now;
        out.push(Request(self.pkt.clone()));
        true
    }
}

/// The listing under way.
struct Listing {
    /// The folder tried ([`LOG_DIRS`]), and whether with times.
    dir: usize,
    timed: bool,
    /// Entries listed so far (the next request's offset), and the logs among them.
    seen: u32,
    got: Vec<LogEntry>,
    waiting: Waiting,
    /// The last request's answer: Ok for a page of entries, else the Nack's error.
    answer: Option<Result<(), u8>>,
}

/// What a download is doing.
enum Phase {
    /// Opening the file: its size comes back.
    Open(Waiting),
    /// A burst sent, and whether anything has come of it.
    Burst { sent: Instant, answered: bool },
    /// ReadFile requests out.
    Reads(Vec<Waiting>),
    /// To decide (the vehicle was armed, or a burst or read ended).
    Next,
}

/// The download under way.
struct Fetch {
    job: usize,
    remote: String,
    size: u64,
    file: std::fs::File,
    part: PathBuf,
    blocks_path: PathBuf,
    /// Which blocks have arrived, a bit each.
    have: Vec<u64>,
    got: u64,
    /// Arrived bytes not yet written: where they start, and them (one contiguous run).
    pending: (u64, Vec<u8>),
    /// A write that failed: the download stops with it (bytes written after it would land
    /// in the wrong place).
    write_err: Option<String>,
    phase: Phase,
    last_rx: Instant,
    /// The time between packets, smoothed: the link's pace.
    gap: f64,
    /// Bursts or reads in a row that brought nothing new, and blocks had when the last
    /// was sent.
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

    fn count(&self) -> u64 {
        (0..self.blocks()).filter(|&b| self.has(b)).count() as u64
    }

    /// Write the bytes waiting. After a failed write nothing more is written.
    fn flush(&mut self) -> Result<(), String> {
        if let Some(e) = &self.write_err {
            return Err(e.clone());
        }
        let (at, buf) = &mut self.pending;
        if !buf.is_empty() {
            let r = self.file.seek(SeekFrom::Start(*at)).and_then(|_| self.file.write_all(buf));
            if let Err(e) = r {
                self.write_err = Some(e.to_string());
                return Err(e.to_string());
            }
            buf.clear();
        }
        Ok(())
    }

    /// Write what has come, and which blocks it is, so a stopped download can go on.
    fn save(&mut self) -> Result<(), String> {
        self.flush()?;
        self.file.flush().map_err(|e| e.to_string())?;
        let mut out = self.size.to_le_bytes().to_vec();
        out.extend(self.have.iter().flat_map(|w| w.to_le_bytes()));
        std::fs::write(&self.blocks_path, out).map_err(|e| e.to_string())
    }

    /// A block of the file, from a burst or a read: where it belongs.
    fn take(&mut self, ofs: u64, data: &[u8], now: Instant) {
        let n = data.len() as u64;
        if !ofs.is_multiple_of(BLOCK) || n == 0 {
            return;
        }
        // The file ends sooner than said: here. (Later than said: it grows, a log still
        // being written.)
        if n < BLOCK && ofs + n < self.size {
            self.size = ofs + n;
            self.got = self.count();
        }
        self.size = self.size.max(ofs + n);
        let dt = now.duration_since(self.last_rx).as_secs_f64();
        if let Phase::Burst { answered: true, .. } = self.phase {
            self.gap = 0.9 * self.gap + 0.1 * dt.min(1.0);
        }
        if let Phase::Burst { answered, .. } = &mut self.phase {
            *answered = true;
        }
        self.last_rx = now;
        if !self.mark(ofs / BLOCK) {
            return;
        }
        self.got += 1;
        let (at, buf) = &self.pending;
        if buf.is_empty() || *at + buf.len() as u64 != ofs || buf.len() >= 1 << 20 {
            // Not following on: what waits is written first. If that fails, the bytes
            // wait no longer (the download stops at the next step, with the error).
            if self.flush().is_err() {
                return;
            }
            self.pending.0 = ofs;
        }
        self.pending.1.extend_from_slice(data);
    }

    /// The first missing block, how many follow it missing, and whether all after it are.
    fn first_gap(&self) -> Option<(u64, u64, bool)> {
        let n = self.blocks();
        let first = (0..n).find(|&b| !self.has(b))?;
        let run = (first..n).take_while(|&b| !self.has(b)).count() as u64;
        Some((first, run, first + run == n))
    }

    /// How long a burst may go quiet before it is taken to have ended: ten packets' time
    /// at the link's pace, within limits.
    fn quiet(&self) -> Duration {
        Duration::from_secs_f64(self.gap * 10.0).clamp(QUIET_MIN, QUIET_MAX)
    }
}

/// Deleting logs: the one asked for now.
struct Deleting {
    id: u16,
    waiting: Waiting,
    /// Its answer: the Nack's error, or 0 for an Ack.
    answer: Option<u8>,
}

/// The FTP client, on the link's thread: frames in ([`Engine::on_frame`]), requests out
/// ([`Engine::step`]).
#[derive(Default)]
pub struct Engine {
    seq: u16,
    /// Sessions of an earlier run reset (once a connection).
    reset: bool,
    list: Option<Listing>,
    fetch: Option<Fetch>,
    delete: Option<Deleting>,
}

impl Engine {
    /// A new request: numbered, and sent.
    fn send(&mut self, mut pkt: Packet, now: Instant, out: &mut Vec<Request>) -> Waiting {
        self.seq = self.seq.wrapping_add(1);
        pkt.seq = self.seq;
        out.push(Request(pkt.clone()));
        Waiting { pkt, sent: now, tries: 0 }
    }

    /// An FTP packet from the vehicle, addressed to us.
    pub fn on_frame(&mut self, r: &Packet, now: Instant) {
        if r.session != SESSION || !matches!(r.opcode, op::ACK | op::NAK) {
            return;
        }
        match r.req_opcode {
            op::LIST | op::LIST_TIMED => {
                if let Some(l) = &mut self.list {
                    if l.waiting.answered_by(r) {
                        l.on_reply(r);
                    }
                }
            }
            op::OPEN_RO => {
                let Some(f) = &mut self.fetch else { return };
                let Phase::Open(w) = &f.phase else { return };
                if !w.answered_by(r) {
                    return;
                }
                match r.error() {
                    None => {
                        let d = |i: usize| r.data.get(i).copied().unwrap_or(0);
                        let size = u32::from_le_bytes([d(0), d(1), d(2), d(3)]);
                        // The size now (the list's may be older, of a log still being written).
                        if size as u64 != f.size {
                            f.size = size as u64;
                            f.got = f.count();
                        }
                        f.phase = Phase::Next;
                    }
                    // A file still open in this session (a TerminateSession lost): closed,
                    // then opened again (see `step_fetch`).
                    Some(err::FAIL) => f.phase = Phase::Next,
                    Some(e) => {
                        f.write_err.get_or_insert(format!("the vehicle couldn't open {}: {}", f.remote, describe(e)));
                    }
                }
            }
            op::BURST => {
                let Some(f) = &mut self.fetch else { return };
                match r.error() {
                    None => f.take(r.offset as u64, &r.data, now),
                    Some(err::EOF) => {
                        // The end of the file, before where it was said to end.
                        let at = r.offset as u64;
                        if at < f.size && (at / BLOCK..f.blocks()).all(|b| !f.has(b)) && at.is_multiple_of(BLOCK) {
                            f.size = at;
                            f.got = f.count();
                        }
                    }
                    Some(_) => {}
                }
                if r.burst_complete || r.error().is_some() {
                    if let Phase::Burst { .. } = f.phase {
                        f.phase = Phase::Next;
                    }
                }
            }
            op::READ => {
                let Some(f) = &mut self.fetch else { return };
                let Phase::Reads(ws) = &mut f.phase else {
                    // A late answer to a read: still a block of the file.
                    if r.error().is_none() {
                        f.take(r.offset as u64, &r.data, now);
                    }
                    return;
                };
                let Some(i) = ws.iter().position(|w| w.answered_by(r)) else { return };
                let w = ws.remove(i);
                match r.error() {
                    None => f.take(w.pkt.offset as u64, &r.data, now),
                    Some(err::EOF) => {
                        let at = w.pkt.offset as u64;
                        if at < f.size && (at / BLOCK..f.blocks()).all(|b| !f.has(b)) {
                            f.size = at;
                            f.got = f.count();
                        }
                    }
                    Some(_) => {}
                }
                if let Phase::Reads(ws) = &f.phase {
                    if ws.is_empty() {
                        f.phase = Phase::Next;
                    }
                }
            }
            op::REMOVE => {
                if let Some(d) = &mut self.delete {
                    if d.waiting.answered_by(r) {
                        d.answer = Some(r.error().unwrap_or(0));
                    }
                }
            }
            _ => {}
        }
    }

    /// What to send now, given the shared state (which it updates: the list, each job's
    /// progress).
    pub fn step(&mut self, sh: &mut Downloads, now: Instant) -> Vec<Request> {
        let mut out = Vec::new();
        if let Some(discard) = sh.cancel.take() {
            self.cancel(sh, discard, now, &mut out);
            return out;
        }
        let wanted = sh.want_list || !sh.delete.is_empty() || sh.jobs.iter().any(|j| j.status == Status::Queued);
        if !self.reset && (wanted || self.list.is_some() || self.fetch.is_some()) {
            self.reset = true;
            self.send(Packet::new(op::RESET, 0, Vec::new()), now, &mut out);
        }
        self.step_list(sh, now, &mut out);
        if self.list.is_none() && !sh.armed {
            if self.fetch.is_none() {
                self.step_delete(sh, now, &mut out);
            }
            if self.delete.is_none() {
                self.step_fetch(sh, now, &mut out);
            }
        } else if let Some(f) = &mut self.fetch {
            // Armed: nothing more asked; what is on its way is still kept. Decided afresh
            // once disarmed.
            f.phase = Phase::Next;
        }
        out
    }

    fn cancel(&mut self, sh: &mut Downloads, discard: bool, now: Instant, out: &mut Vec<Request>) {
        if let Some(mut f) = self.fetch.take() {
            let _ = f.save();
            sh.jobs[f.job].status = Status::Stopped;
            self.send(Packet::new(op::TERMINATE, 0, Vec::new()), now, out);
        }
        for j in &mut sh.jobs {
            if j.status == Status::Queued {
                j.status = Status::Stopped;
            }
            if discard && j.status == Status::Stopped {
                let (part, blocks) = part_paths(&j.path);
                let _ = std::fs::remove_file(part);
                let _ = std::fs::remove_file(blocks);
            }
        }
        if self.list.take().is_some() {
            sh.listing = false;
        }
        sh.want_list = false;
        // A deletion asked for is answered or not: no more after it.
        sh.delete.clear();
    }

    fn step_list(&mut self, sh: &mut Downloads, now: Instant, out: &mut Vec<Request>) {
        if sh.want_list && self.fetch.is_none() && self.delete.is_none() {
            sh.want_list = false;
            sh.listing = true;
            sh.list_note = None;
            let waiting = self.send(Packet::path(op::LIST_TIMED, 0, LOG_DIRS[0]), now, out);
            self.list = Some(Listing { dir: 0, timed: true, seen: 0, got: Vec::new(), waiting, answer: None });
            return;
        }
        let Some(l) = &mut self.list else { return };
        let ended = match l.next() {
            Next::Wait => {
                if l.waiting.retry(now, out) {
                    return;
                }
                Err("The vehicle didn't answer over MAVLink FTP: is it ArduPilot, with FTP on?".to_string())
            }
            Next::Ask(pkt) => {
                let w = self.send(pkt, now, out);
                let l = self.list.as_mut().expect("listing");
                l.waiting = w;
                l.answer = None;
                return;
            }
            Next::Done => Ok(()),
            Next::NoFolder => Err(format!(
                "No log folder on the vehicle (looked in {}). A board that logs to a flash chip rather than an \
                 SD card has none, and its logs can't be downloaded over MAVLink FTP.",
                LOG_DIRS.join(", ")
            )),
        };
        let mut l = self.list.take().expect("listing");
        sh.listing = false;
        match ended {
            Ok(()) => {
                l.got.sort_by_key(|e| e.id);
                sh.entries = Some(l.got);
                sh.dir = Some(LOG_DIRS[l.dir].to_string());
            }
            Err(e) => sh.list_note = Some(e),
        }
    }

    fn step_delete(&mut self, sh: &mut Downloads, now: Instant, out: &mut Vec<Request>) {
        if let Some(d) = &mut self.delete {
            if let Some(e) = d.answer {
                let id = d.id;
                if e == 0 || e == err::NOT_FOUND {
                    if let Some(v) = &mut sh.entries {
                        v.retain(|x| x.id != id);
                    }
                } else {
                    sh.list_note = Some(format!("Log {id} couldn't be deleted: {}", describe(e)));
                }
                self.delete = None;
            } else if !d.waiting.retry(now, out) {
                sh.list_note = Some(format!("Log {} wasn't deleted: the vehicle didn't answer", d.id));
                self.delete = None;
                sh.delete.clear();
            }
        }
        if self.delete.is_none() {
            while let Some(id) = (!sh.delete.is_empty()).then(|| sh.delete.remove(0)) {
                let Some(e) = sh.entries.as_ref().and_then(|v| v.iter().find(|e| e.id == id)) else { continue };
                let pkt = Packet::path(op::REMOVE, 0, &e.path);
                let waiting = self.send(pkt, now, out);
                self.delete = Some(Deleting { id, waiting, answer: None });
                break;
            }
        }
        sh.deleting = self.delete.is_some();
    }

    fn step_fetch(&mut self, sh: &mut Downloads, now: Instant, out: &mut Vec<Request>) {
        if self.fetch.is_none() {
            let Some(i) = sh.jobs.iter().position(|j| j.status == Status::Queued) else { return };
            match start(&sh.jobs[i], i, now) {
                Ok(mut f) => {
                    let pkt = Packet::path(op::OPEN_RO, 0, &f.remote);
                    f.phase = Phase::Open(self.send(pkt, now, out));
                    self.fetch = Some(f);
                }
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
            let bytes = f.got.saturating_sub(f.rate_mark.1) as f64 * BLOCK as f64;
            let r = bytes / since.as_secs_f64();
            f.rate = if f.rate == 0.0 { r } else { 0.5 * f.rate + 0.5 * r };
            f.rate_mark = (now, f.got);
        }
        sh.jobs[f.job].status = Status::Running { done: (f.got * BLOCK).min(f.size), rate: f.rate };
        let failed = |engine: &mut Engine, sh: &mut Downloads, why: String, out: &mut Vec<Request>| {
            let mut f = engine.fetch.take().expect("a fetch");
            let _ = f.save();
            sh.jobs[f.job].status = Status::Failed(why);
            engine.send(Packet::new(op::TERMINATE, 0, Vec::new()), now, out);
        };
        if let Some(e) = f.write_err.clone() {
            let why = if e.starts_with("the vehicle") { e } else { format!("can't write the download: {e}") };
            return failed(self, sh, why, out);
        }
        if now.duration_since(f.saved) >= SAVE_EVERY {
            f.saved = now;
            if let Err(e) = f.save() {
                return failed(self, sh, format!("can't write the download: {e}"), out);
            }
        }
        if f.got >= f.blocks() && !matches!(f.phase, Phase::Open(_)) {
            let f = self.fetch.take().expect("a fetch");
            let job = f.job;
            sh.jobs[job].status = match finish(f, &sh.jobs[job].path) {
                Ok(p) => Status::Done(p),
                Err(e) => Status::Failed(e),
            };
            self.send(Packet::new(op::TERMINATE, 0, Vec::new()), now, out);
            return;
        }
        let (quiet, last_rx) = (f.quiet(), f.last_rx);
        match &mut f.phase {
            Phase::Open(w) => {
                if !w.retry(now, out) {
                    return failed(self, sh, "the vehicle didn't answer (download again to go on)".into(), out);
                }
                return;
            }
            Phase::Burst { sent, answered } => {
                let wait = if *answered { quiet } else { ANSWER_WAIT };
                let since = now.duration_since(if *answered { last_rx } else { *sent });
                if since < wait {
                    return;
                }
            }
            Phase::Reads(ws) => {
                let mut ok = true;
                for w in ws.iter_mut() {
                    ok &= w.retry(now, out);
                }
                if ok {
                    return;
                }
            }
            Phase::Next => {}
        }
        // What came of the last burst or reads.
        if f.got == f.got_at_request {
            f.tries += 1;
        } else {
            f.tries = 0;
        }
        if f.tries > TRIES {
            return failed(self, sh, "the vehicle stopped sending (download again to go on from here)".into(), out);
        }
        f.got_at_request = f.got;
        let Some((first, run, tail)) = f.first_gap() else {
            // Nothing missing: done at the next step.
            f.phase = Phase::Next;
            return;
        };
        if tail || run >= BURST_MIN {
            let pkt = burst_request((first * BLOCK).min(u32::MAX as u64) as u32);
            self.send(pkt, now, out);
            let f = self.fetch.as_mut().expect("a fetch");
            f.phase = Phase::Burst { sent: now, answered: false };
        } else {
            let missing: Vec<u64> = (first..f.blocks()).filter(|&b| !f.has(b)).take(READS).collect();
            let mut ws = Vec::new();
            for b in missing {
                let pkt = read_request((b * BLOCK).min(u32::MAX as u64) as u32);
                ws.push(self.send(pkt, now, out));
            }
            self.fetch.as_mut().expect("a fetch").phase = Phase::Reads(ws);
        }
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
        self.delete = None;
        sh.delete.clear();
        sh.deleting = false;
    }
}

/// A BurstReadFile from `ofs`, a block a packet. A read request's `size` is the bytes
/// wanted a packet; [`Packet::encode`] takes it from the data's length, so the data is that
/// many zeros (MAVLink 2 drops them on the wire).
fn burst_request(ofs: u32) -> Packet {
    Packet::new(op::BURST, ofs, vec![0; BLOCK as usize])
}

/// A ReadFile of the block at `ofs`.
fn read_request(ofs: u32) -> Packet {
    Packet::new(op::READ, ofs, vec![0; BLOCK as usize])
}

/// What comes next in a listing.
enum Next {
    Wait,
    Ask(Packet),
    Done,
    NoFolder,
}

impl Listing {
    fn on_reply(&mut self, r: &Packet) {
        if self.answer.is_some() {
            return;
        }
        self.answer = Some(match r.error() {
            None => {
                let (logs, n) = parse_listing(&r.data, LOG_DIRS[self.dir]);
                self.seen += n;
                self.got.extend(logs);
                Ok(())
            }
            Some(e) => Err(e),
        });
    }

    /// What to do after the last answer (or while waiting for it).
    fn next(&mut self) -> Next {
        let Some(answer) = self.answer else { return Next::Wait };
        let opcode = if self.timed { op::LIST_TIMED } else { op::LIST };
        match answer {
            // A page of entries: the next.
            Ok(()) => Next::Ask(Packet::path(opcode, self.seen, LOG_DIRS[self.dir])),
            Err(err::EOF) => Next::Done,
            // Firmware without times (or one that can't list this folder with them).
            Err(_) if self.timed && self.seen == 0 => {
                self.timed = false;
                Next::Ask(Packet::path(op::LIST, 0, LOG_DIRS[self.dir]))
            }
            // Not this folder: the next, with times again.
            Err(_) if self.seen == 0 && self.dir + 1 < LOG_DIRS.len() => {
                self.dir += 1;
                self.timed = true;
                Next::Ask(Packet::path(op::LIST_TIMED, 0, LOG_DIRS[self.dir]))
            }
            Err(_) if self.seen == 0 => Next::NoFolder,
            // Failed part way: what was listed.
            Err(_) => Next::Done,
        }
    }
}

/// An FTP error, in words.
fn describe(e: u8) -> &'static str {
    match e {
        err::FAIL => "it failed",
        2 => "a file system error",
        3 => "a bad request size",
        4 => "no such session",
        5 => "no FTP session free",
        err::EOF => "end of file",
        err::UNKNOWN_COMMAND => "not supported",
        8 => "it exists",
        9 => "it is protected",
        err::NOT_FOUND => "no such file",
        _ => "an unknown error",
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
        remote: j.entry.path.clone(),
        size,
        file,
        part,
        blocks_path,
        have,
        got: 0,
        pending: (0, Vec::new()),
        write_err: None,
        phase: Phase::Next,
        last_rx: now,
        gap: 0.01,
        tries: 0,
        got_at_request: u64::MAX,
        saved: now,
        rate_mark: (now, 0),
        rate: 0.0,
    };
    f.got = f.count();
    f.rate_mark.1 = f.got;
    Ok(f)
}

/// A complete download: cut to its size and moved into place (a free name if its own is
/// taken meanwhile). Its blocks list goes.
fn finish(mut f: Fetch, path: &Path) -> Result<PathBuf, String> {
    let err = |e: String| format!("can't write the download: {e}");
    f.flush().map_err(err)?;
    let io = |e: std::io::Error| format!("can't write the download: {e}");
    f.file.set_len(f.size).map_err(io)?;
    f.file.sync_all().map_err(io)?;
    drop(f.file);
    let to = free_path(path);
    std::fs::rename(&f.part, &to).map_err(io)?;
    let _ = std::fs::remove_file(&f.blocks_path);
    Ok(to)
}

/// A vehicle's FTP server, as `GCS_FTP.cpp` behaves, for tests here and of the link.
#[cfg(test)]
pub(crate) mod sim {
    use super::*;

    pub struct Server {
        /// The log folder, and its files (name, bytes, time).
        pub dir: String,
        pub files: Vec<(String, Vec<u8>, u32)>,
        /// Firmware without ListDirectoryWithTime.
        pub no_times: bool,
        open: Option<usize>,
        /// A burst under way: file, offset, packets left, its seq.
        burst: Option<(usize, u64, u32, u16)>,
        /// Replies waiting to go (answers to single requests), and the last, for repeats.
        queue: Vec<Packet>,
        last: Option<(u16, Packet)>,
        pub per_tick: usize,
        /// Replies lost: every n-th, and all of them for a stretch of ticks (the link out).
        pub lose_every: u64,
        pub lose_burst: std::ops::Range<u64>,
        pub sent: u64,
        ticks: u64,
    }

    impl Server {
        pub fn new(dir: &str, files: Vec<(String, Vec<u8>, u32)>) -> Self {
            Server {
                dir: dir.into(),
                files,
                no_times: false,
                open: None,
                burst: None,
                queue: Vec::new(),
                last: None,
                per_tick: 40,
                lose_every: u64::MAX,
                lose_burst: 0..0,
                sent: 0,
                ticks: 0,
            }
        }

        pub fn busy(&self) -> bool {
            self.burst.is_some()
        }

        fn file(&self, path: &str) -> Option<usize> {
            let name = path.strip_prefix(&self.dir)?.trim_start_matches('/');
            self.files.iter().position(|(n, _, _)| n == name)
        }

        pub fn handle(&mut self, q: &Packet) {
            let mut r =
                Packet { seq: q.seq.wrapping_add(1), session: q.session, req_opcode: q.opcode, ..Default::default() };
            // A repeat: the reply it had.
            if let Some((seq, last)) = &self.last {
                if *seq == q.seq && q.opcode != op::BURST {
                    self.queue.push(last.clone());
                    return;
                }
            }
            let path = String::from_utf8_lossy(&q.data).trim_end_matches('\0').to_string();
            let nak = |r: &mut Packet, e: u8| {
                r.opcode = op::NAK;
                r.data = vec![e];
            };
            r.opcode = op::ACK;
            match q.opcode {
                op::RESET | op::TERMINATE => {
                    self.open = None;
                    self.burst = None;
                }
                op::LIST_TIMED if self.no_times => nak(&mut r, err::UNKNOWN_COMMAND),
                op::LIST | op::LIST_TIMED => {
                    if path.trim_end_matches('/') != self.dir {
                        nak(&mut r, err::NOT_FOUND);
                    } else {
                        let mut entries: Vec<String> = vec!["D.".into(), "D..".into()];
                        entries.push(if q.opcode == op::LIST_TIMED {
                            "FLASTLOG.TXT\t3\t0".into()
                        } else {
                            "FLASTLOG.TXT\t3".into()
                        });
                        for (n, b, t) in &self.files {
                            entries.push(if q.opcode == op::LIST_TIMED {
                                format!("F{n}\t{}\t{t}", b.len())
                            } else {
                                format!("F{n}\t{}", b.len())
                            });
                        }
                        let mut d = Vec::new();
                        for e in entries.iter().skip(q.offset as usize) {
                            if d.len() + e.len() + 1 > BLOCK as usize {
                                break;
                            }
                            d.extend(e.as_bytes());
                            d.push(0);
                        }
                        if d.is_empty() {
                            nak(&mut r, err::EOF);
                        } else {
                            r.data = d;
                        }
                    }
                }
                op::OPEN_RO => match (self.open, self.file(&path)) {
                    (Some(_), _) => nak(&mut r, err::FAIL),
                    (None, None) => nak(&mut r, err::NOT_FOUND),
                    (None, Some(i)) => {
                        self.open = Some(i);
                        r.data = (self.files[i].1.len() as u32).to_le_bytes().to_vec();
                    }
                },
                op::READ => match self.open {
                    None => nak(&mut r, err::NOT_FOUND),
                    Some(i) => {
                        let b = &self.files[i].1;
                        let at = (q.offset as usize).min(b.len());
                        let n = (b.len() - at).min(q.data.len().max(1)).min(BLOCK as usize);
                        if n == 0 {
                            nak(&mut r, err::EOF);
                        } else {
                            r.offset = q.offset;
                            r.data = b[at..at + n].to_vec();
                        }
                    }
                },
                op::BURST => match self.open {
                    None => nak(&mut r, err::NOT_FOUND),
                    Some(i) => {
                        self.burst = Some((i, q.offset as u64, 2000, q.seq.wrapping_add(1)));
                        return;
                    }
                },
                op::REMOVE => match self.file(&path) {
                    None => nak(&mut r, err::NOT_FOUND),
                    Some(i) => {
                        self.files.remove(i);
                    }
                },
                _ => nak(&mut r, err::UNKNOWN_COMMAND),
            }
            self.last = Some((q.seq, r.clone()));
            self.queue.push(r);
        }

        fn lost(&mut self) -> bool {
            self.sent += 1;
            self.sent.is_multiple_of(self.lose_every) || self.lose_burst.contains(&self.ticks)
        }

        /// The packets of one tick.
        pub fn tick(&mut self) -> Vec<Packet> {
            self.ticks += 1;
            let mut out = Vec::new();
            for r in std::mem::take(&mut self.queue) {
                if !self.lost() {
                    out.push(r);
                }
            }
            for _ in 0..self.per_tick {
                let Some((i, ofs, left, seq)) = &mut self.burst else { break };
                let b = &self.files[*i].1;
                let at = (*ofs as usize).min(b.len());
                let n = (b.len() - at).min(BLOCK as usize);
                let mut r = Packet {
                    seq: *seq,
                    session: SESSION,
                    opcode: op::ACK,
                    req_opcode: op::BURST,
                    offset: *ofs as u32,
                    ..Default::default()
                };
                if n == 0 {
                    r.opcode = op::NAK;
                    r.data = vec![err::EOF];
                    r.burst_complete = true;
                    self.burst = None;
                } else {
                    r.data = b[at..at + n].to_vec();
                    *ofs += n as u64;
                    *seq = seq.wrapping_add(1);
                    *left -= 1;
                    r.burst_complete = *left == 0;
                    if *left == 0 {
                        self.burst = None;
                    }
                }
                if !self.lost() {
                    out.push(r);
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sim::Server;
    use super::*;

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

    fn server(dir: &str, sizes: &[usize]) -> Server {
        let files = sizes
            .iter()
            .enumerate()
            .map(|(i, &n)| (format!("{:08}.BIN", i + 1), log_bytes(n, i as u64 + 7), 1_766_000_000 + i as u32))
            .collect();
        Server::new(dir, files)
    }

    /// Run the engine against the server for at most `secs` of simulated time, 10 ms a tick.
    fn run(e: &mut Engine, sh: &mut Downloads, v: &mut Server, secs: f64) {
        let mut now = Instant::now();
        for _ in 0..(secs * 100.0) as usize {
            for r in e.step(sh, now) {
                v.handle(&r.0);
            }
            for p in v.tick() {
                e.on_frame(&p, now);
            }
            if !sh.busy() && e.list.is_none() && e.fetch.is_none() && e.delete.is_none() && !v.busy() {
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

    fn listed(v: &mut Server) -> (Engine, Downloads) {
        let (mut e, mut sh) = (Engine::default(), Downloads { want_list: true, ..Default::default() });
        run(&mut e, &mut sh, v, 30.0);
        (e, sh)
    }

    /// Lists, then downloads every log exactly, over a link that loses every 37th packet and
    /// is out for a second and a half part way, with sizes on and off the 239-byte blocks
    /// and longer than a burst.
    #[test]
    fn lists_and_downloads_exactly_over_a_lossy_link() {
        let d = dir("lossy");
        let mut v = server("/APM/LOGS", &[900, 623_457, 0, 239 * 1000]);
        v.lose_every = 37;
        v.lose_burst = 120..270;
        let (mut e, mut sh) = listed(&mut v);
        let entries = sh.entries.clone().expect("listed");
        assert_eq!(entries.len(), 4, "{:?}", sh.list_note);
        assert_eq!(
            entries[1],
            LogEntry { id: 2, time_utc: 1_766_000_001, size: 623_457, path: "/APM/LOGS/00000002.BIN".into() }
        );
        assert_eq!(sh.dir.as_deref(), Some("/APM/LOGS"));
        for en in &entries {
            sh.jobs.push(Job::new(en.clone(), d.join(file_name(en))));
        }
        run(&mut e, &mut sh, &mut v, 300.0);
        for (j, (_, want, _)) in sh.jobs.iter().zip(&v.files) {
            let Status::Done(p) = &j.status else { panic!("{:?}", j.status) };
            assert!(std::fs::read(p).unwrap() == *want, "log {} exact", j.entry.id);
            assert!(!part_paths(&j.path).0.exists() && !part_paths(&j.path).1.exists(), "no leftovers");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Firmware without timed listings, logging where SITL does: the folder is found, the
    /// logs listed without times (named by number).
    #[test]
    fn older_firmware_and_other_folders_are_listed() {
        let mut v = server("logs", &[1000, 2000]);
        v.no_times = true;
        let (_, sh) = listed(&mut v);
        let entries = sh.entries.expect("listed");
        assert_eq!(entries.iter().map(|e| (e.id, e.time_utc)).collect::<Vec<_>>(), [(1, 0), (2, 0)]);
        assert_eq!(entries[0].path, "logs/00000001.BIN");
        assert_eq!(file_name(&entries[0]), "log 1.bin");
        // No log folder at all.
        let mut v = server("/nowhere", &[10]);
        let (_, sh) = listed(&mut v);
        assert!(sh.entries.is_none());
        assert!(sh.list_note.unwrap().starts_with("No log folder"));
    }

    /// Stopped part way, the download goes on from what it has: the blocks already there
    /// aren't asked for again. Stop and discard leaves nothing.
    #[test]
    fn a_stopped_download_goes_on_from_where_it_was() {
        let d = dir("resume");
        let mut v = server("/APM/LOGS", &[239 * 5000 + 17]);
        v.per_tick = 10;
        let (_, mut sh) = listed(&mut v);
        let entry = sh.entries.clone().unwrap()[0].clone();
        let path = d.join("x.bin");
        sh.jobs.push(Job::new(entry.clone(), path.clone()));
        let mut e = Engine::default();
        run(&mut e, &mut sh, &mut v, 2.5);
        assert!(matches!(sh.jobs[0].status, Status::Running { .. }), "{:?}", sh.jobs[0].status);
        sh.cancel = Some(false);
        for r in e.step(&mut sh, Instant::now()) {
            v.handle(&r.0);
        }
        assert_eq!(sh.jobs[0].status, Status::Stopped);
        assert!(!v.busy(), "the burst stopped with the session");
        assert!(part_paths(&path).0.exists() && part_paths(&path).1.exists());
        // Again, with a new engine (as after reconnecting).
        let sent_before = v.sent;
        sh.jobs[0].status = Status::Queued;
        let mut e = Engine::default();
        run(&mut e, &mut sh, &mut v, 120.0);
        assert!(matches!(&sh.jobs[0].status, Status::Done(p) if std::fs::read(p).unwrap() == v.files[0].1));
        assert!(v.sent - sent_before < 5000 * 3 / 4, "went on rather than starting over");
        // Stopped and discarded: nothing left beside it.
        let other = d.join("y.bin");
        sh.jobs.push(Job::new(entry, other.clone()));
        run(&mut e, &mut sh, &mut v, 1.0);
        sh.cancel = Some(true);
        e.step(&mut sh, Instant::now());
        assert!(!part_paths(&other).0.exists() && !part_paths(&other).1.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A vehicle that stops answering: the download gives up, keeping nothing half-written
    /// under the log's name; an armed vehicle is asked for no data.
    #[test]
    fn gives_up_on_silence_and_waits_while_armed() {
        let d = dir("silent");
        let mut v = server("/APM/LOGS", &[9000]);
        let (mut e, mut sh) = listed(&mut v);
        let entry = sh.entries.clone().unwrap()[0].clone();
        sh.jobs.push(Job::new(entry, d.join("y.bin")));
        sh.armed = true;
        assert!(e.step(&mut sh, Instant::now()).is_empty(), "armed: nothing sent");
        sh.armed = false;
        v.lose_every = 1;
        run(&mut e, &mut sh, &mut v, 120.0);
        assert!(matches!(&sh.jobs[0].status, Status::Failed(_)), "{:?}", sh.jobs[0].status);
        assert!(!d.join("y.bin").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A log deleted on the vehicle is gone from it and from the list; the others stay.
    #[test]
    fn deletes_one_log() {
        let mut v = server("/APM/LOGS", &[100, 200, 300]);
        let (mut e, mut sh) = listed(&mut v);
        sh.delete.push(2);
        run(&mut e, &mut sh, &mut v, 10.0);
        assert_eq!(v.files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["00000001.BIN", "00000003.BIN"]);
        assert_eq!(sh.entries.unwrap().iter().map(|e| e.id).collect::<Vec<_>>(), [1, 3]);
        assert!(sh.list_note.is_none());
    }

    #[test]
    fn packets_encode_as_the_definitions_lay_them_out() {
        let d = tlog::Dialect::bundled();
        let mut p = Packet::path(op::OPEN_RO, 7, "/APM/LOGS/00000001.BIN");
        p.seq = 513;
        let (id, payload) = Request(p.clone()).payload((1, 1));
        let frame = tlog::encode(d, id, 200, 155, 0, &payload).expect("known message");
        let (got_id, sys, comp, back) = tlog::frame_parts(&frame).unwrap();
        assert_eq!((got_id, sys, comp), (FILE_TRANSFER_PROTOCOL, 200, 155));
        assert_eq!(addressed_to(back, (1, 1)), Some(p));
        assert_eq!(addressed_to(back, (2, 1)), None);
        let (logs, n) =
            parse_listing(b"D.\0FLASTLOG.TXT\t3\t0\0F00000012.BIN\t4096\t1766000000\0Fnotes.txt\t1\0", "/APM/LOGS/");
        assert_eq!(n, 4);
        assert_eq!(
            logs,
            [LogEntry { id: 12, time_utc: 1_766_000_000, size: 4096, path: "/APM/LOGS/00000012.BIN".into() }]
        );
        assert_eq!(file_name(&LogEntry { id: 4, time_utc: 0, size: 1, path: String::new() }), "log 4.bin");
    }
}
