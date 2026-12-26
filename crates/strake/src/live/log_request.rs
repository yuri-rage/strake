//! Logs of a board that keeps them in raw blocks on a flash chip (ArduPilot's
//! `AP_Logger_Block`), which MAVLink FTP can't reach: listed with LOG_REQUEST_LIST, read
//! with LOG_REQUEST_DATA, and all erased at once with LOG_ERASE, as ArduPilot serves them
//! (`AP_Logger_MAVLinkLogTransfer.cpp`). Used only for a vehicle whose LOG_BACKEND_TYPE has
//! Block set and File not ([`super::download::Downloader`]).
//!
//! What the firmware does, and how this works with it:
//! - It answers only while disarmed (armed, it sends "Disarm for log download"), so nothing
//!   is asked while the vehicle is armed, listing included.
//! - One transfer at a time: a request that comes while one is under way is dropped with no
//!   answer. So one request is out at a time, and the next waits until the last has ended
//!   (all it asked for came, or the link went quiet).
//! - LOG_ENTRY numbers are places in the list (1 is the oldest), not the logs' own numbers.
//!   A full chip overwrites its oldest log, and every place moves down one: so before each
//!   download its entry is asked for again, and a list that changed fails the download (to
//!   be listed again) rather than saving another log under this one's name.
//! - A listed size is whole flash pages, the last partly empty: the log ends where a
//!   LOG_DATA brings fewer than 90 bytes.
//! - LOG_REQUEST_DATA streams from an offset, 90 bytes a message, up to its count or the
//!   log's end. Each message carries its offset, so a lost one is a hole, asked for again
//!   once the stream has ended.
//! - While a Block backend lists or sends, the vehicle logs nothing (and for 10 s after the
//!   last request). A transfer ends by itself at the end of what was asked; one stopped part
//!   way is ended with LOG_REQUEST_END, so logging resumes.
//! - LOG_ERASE erases every log. Its only answer is STATUSTEXT "Chip erase started", and
//!   "Chip erase complete" once done.
//! - A download stopped part way keeps what it has beside the destination, as an FTP one
//!   does (`.part`, and `.part.blocks` for which 90-byte pieces those are).

use super::download::{free_path, part_paths, Downloads, Job, LogEntry, Status};
use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const PARAM_VALUE: u32 = 22;
pub const LOG_ENTRY: u32 = 118;
pub const LOG_DATA: u32 = 120;
pub const STATUSTEXT: u32 = 253;
const PARAM_REQUEST_READ: u32 = 20;
const LOG_REQUEST_LIST: u32 = 117;
const LOG_REQUEST_DATA: u32 = 119;
const LOG_ERASE: u32 = 121;
const LOG_REQUEST_END: u32 = 122;

/// Bytes of a log in one LOG_DATA.
const CHUNK: u64 = 90;
/// Times to ask for the same thing before giving up.
const TRIES: u32 = 8;
/// How long to wait for a first answer to a request.
const ANSWER_WAIT: Duration = Duration::from_millis(1500);
/// The shortest and longest a stream may go quiet before it is taken to have ended.
const QUIET_MIN: Duration = Duration::from_millis(400);
const QUIET_MAX: Duration = Duration::from_millis(3000);
/// How long a download may bring nothing new before it is given up.
const STALL: Duration = Duration::from_secs(20);
/// How often what has arrived is written to disk (and which pieces, for resuming).
const SAVE_EVERY: Duration = Duration::from_secs(2);
/// How long an erase may take before the list is asked for anyway.
const ERASE_WAIT: Duration = Duration::from_secs(120);
/// The start of a `.part.blocks` file of this kind (an FTP download's has none). Then the
/// listed size and the log's end (`u64::MAX` while not known), and the pieces' bits.
const BLOCKS_MAGIC: &[u8; 4] = b"LR9E";

/// A message for the vehicle.
#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// PARAM_REQUEST_READ, by name.
    ParamRead(&'static str),
    /// LOG_REQUEST_LIST, of list places `start` to `end`.
    List(u16, u16),
    /// LOG_REQUEST_DATA: `count` bytes of log `id` from `ofs`.
    Data {
        id: u16,
        ofs: u32,
        count: u32,
    },
    Erase,
    End,
}

impl Msg {
    /// The message id, and its payload in wire order (fields by size, largest first), to
    /// `target` (system, component).
    pub fn payload(&self, (sys, comp): (u8, u8)) -> (u32, Vec<u8>) {
        match self {
            Msg::ParamRead(name) => {
                // param_index (i16; -1: by name), target, param_id (char[16])
                let mut p = (-1i16).to_le_bytes().to_vec();
                p.extend([sys, comp]);
                let mut id = name.as_bytes().to_vec();
                id.resize(16, 0);
                p.extend(id);
                (PARAM_REQUEST_READ, p)
            }
            Msg::List(start, end) => {
                let mut p = start.to_le_bytes().to_vec();
                p.extend(end.to_le_bytes());
                p.extend([sys, comp]);
                (LOG_REQUEST_LIST, p)
            }
            Msg::Data { id, ofs, count } => {
                let mut p = ofs.to_le_bytes().to_vec();
                p.extend(count.to_le_bytes());
                p.extend(id.to_le_bytes());
                p.extend([sys, comp]);
                (LOG_REQUEST_DATA, p)
            }
            Msg::Erase => (LOG_ERASE, vec![sys, comp]),
            Msg::End => (LOG_REQUEST_END, vec![sys, comp]),
        }
    }
}

/// A payload's byte `i` (MAVLink 2 cuts trailing zeros: a byte past the end is 0).
fn byte(p: &[u8], i: usize) -> u8 {
    p.get(i).copied().unwrap_or(0)
}

fn u16_at(p: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([byte(p, i), byte(p, i + 1)])
}

fn u32_at(p: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([byte(p, i), byte(p, i + 1), byte(p, i + 2), byte(p, i + 3)])
}

/// A PARAM_VALUE's name and value.
pub fn param_value(p: &[u8]) -> (String, f32) {
    let name: Vec<u8> = (8..24).map(|i| byte(p, i)).take_while(|&b| b != 0).collect();
    (String::from_utf8_lossy(&name).into_owned(), f32::from_bits(u32_at(p, 0)))
}

/// A STATUSTEXT's text.
fn status_text(p: &[u8]) -> String {
    let t: Vec<u8> = (1..51).map(|i| byte(p, i)).take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&t).into_owned()
}

/// The listing under way.
struct Listing {
    /// When the last request went, and how often it has been asked.
    asked: Instant,
    tries: u32,
    /// The last place in the list, once an entry says (0: no logs).
    last: Option<u16>,
    /// The number of logs, as the last entry said.
    num: u16,
    got: BTreeMap<u16, LogEntry>,
    /// When the last entry came, since the last request.
    last_rx: Option<Instant>,
}

/// A log's entry as the vehicle lists it now: the number of logs, its size and its time.
type Listed = (u16, u32, u32);

/// The request under way of a download: the pieces it asked for (`to` is past the last),
/// when, and whether anything has come of it.
struct Asked {
    at: Instant,
    from: u64,
    to: u64,
    answered: bool,
    /// The log's end came (a short LOG_DATA): the stream is over.
    ended: bool,
}

/// The download under way.
struct Fetch {
    job: usize,
    id: u16,
    /// The size as listed (whole pages), until the end is known; then the log's.
    size: u64,
    /// The log ends here (a short LOG_DATA said so).
    end: Option<u64>,
    file: std::fs::File,
    part: PathBuf,
    blocks_path: PathBuf,
    /// The listed size, which the pieces file is kept for.
    listed: u64,
    /// Which pieces have arrived, a bit each.
    have: Vec<u64>,
    got: u64,
    /// Arrived bytes not yet written: where they start, and them (one run).
    pending: (u64, Vec<u8>),
    write_err: Option<String>,
    asked: Option<Asked>,
    /// The entry asked for again before the download (when, how often), and its answer
    /// (num_logs, size, time); None once it matched.
    check: Option<(Instant, u32, Option<Listed>)>,
    /// Requests in a row that brought nothing.
    unanswered: u32,
    last_rx: Instant,
    last_new: Instant,
    /// The time between LOG_DATA messages, smoothed (seconds).
    gap: Option<f64>,
    saved: Instant,
    rate_mark: (Instant, u64),
    rate: f64,
}

impl Fetch {
    fn pieces(&self) -> u64 {
        self.size.div_ceil(CHUNK)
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

    fn unmark(&mut self, b: u64) {
        if let Some(w) = self.have.get_mut((b / 64) as usize) {
            *w &= !(1 << (b % 64));
        }
    }

    fn count(&self) -> u64 {
        (0..self.pieces()).filter(|&b| self.has(b)).count() as u64
    }

    /// The first missing piece, and how many follow it missing.
    fn first_gap(&self) -> Option<(u64, u64)> {
        let n = self.pieces();
        let first = (0..n).find(|&b| !self.has(b))?;
        let run = (first..n).take_while(|&b| !self.has(b)).count() as u64;
        Some((first, run))
    }

    /// How long a stream may go quiet before it is taken to have ended: many times its
    /// pace, so a slow radio isn't hurried.
    fn quiet(&self) -> Duration {
        self.gap.map_or(QUIET_MAX, |g| Duration::from_secs_f64(g * 30.0).clamp(QUIET_MIN, QUIET_MAX))
    }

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

    /// Write what has come, and which pieces it is, so a stopped download can go on.
    fn save(&mut self) -> Result<(), String> {
        self.flush()?;
        self.file.flush().map_err(|e| e.to_string())?;
        let mut out = BLOCKS_MAGIC.to_vec();
        out.extend(self.listed.to_le_bytes());
        out.extend(self.end.unwrap_or(u64::MAX).to_le_bytes());
        out.extend(self.have.iter().flat_map(|w| w.to_le_bytes()));
        crate::util::write_atomic(&self.blocks_path, &out).map_err(|e| e.to_string())
    }

    /// A LOG_DATA of this log: its bytes where they belong.
    fn take(&mut self, ofs: u64, data: &[u8], now: Instant) {
        if !ofs.is_multiple_of(CHUNK) {
            return;
        }
        let gap = now.duration_since(self.last_rx).as_secs_f64().min(1.0);
        if self.asked.as_ref().is_some_and(|a| a.answered) {
            self.gap = Some(self.gap.map_or(gap, |g| g + (gap - g) * 0.1));
        }
        self.last_rx = now;
        let n = data.len() as u64;
        if let Some(a) = &mut self.asked {
            a.answered = true;
            if n < CHUNK {
                a.ended = true;
            }
        }
        if n < CHUNK {
            // The log's end: here (the pages after it hold nothing of it).
            let end = ofs + n;
            if self.end.is_none_or(|e| end < e) && (end.div_ceil(CHUNK)..self.pieces()).all(|b| !self.has(b)) {
                self.end = Some(end);
                self.size = end;
                self.got = self.count();
            }
        }
        if n == 0 || ofs >= self.size || !self.mark(ofs / CHUNK) {
            return;
        }
        self.got += 1;
        self.last_new = now;
        let (at, buf) = &self.pending;
        if buf.is_empty() || *at + buf.len() as u64 != ofs || buf.len() >= 1 << 20 {
            if self.flush().is_err() {
                return;
            }
            self.pending.0 = ofs;
        }
        self.pending.1.extend_from_slice(data);
    }
}

/// An erase under way: when LOG_ERASE went, how often, and whether the vehicle said it
/// started.
struct Erasing {
    sent: Instant,
    tries: u32,
    started: bool,
    done: bool,
}

/// Disk work decided in [`Engine::step`], done in [`Engine::disk`] with nothing locked.
enum Disk {
    Save,
    Finish(Fetch, PathBuf),
    Keep(Fetch),
    Remove(PathBuf),
}

/// The LOG_REQUEST client, on the link's thread.
#[derive(Default)]
pub struct Engine {
    list: Option<Listing>,
    fetch: Option<Fetch>,
    erase: Option<Erasing>,
    disk: Vec<Disk>,
    /// The number of logs and the last place, as the last listing's entries said (the
    /// list may lack some, lost on the link): what a download's entry is checked against.
    counted: (u16, u16),
    /// A transfer was asked for since the last LOG_REQUEST_END: one is sent once nothing
    /// is left to do, so the vehicle logs again.
    to_end: bool,
}

impl Engine {
    /// Whether a frame is an answer to what this engine asked (and so not one to keep in
    /// the recording: a download's data is in its file).
    pub fn claims(&self, id: u32, p: &[u8]) -> bool {
        match id {
            LOG_DATA => self.fetch.as_ref().is_some_and(|f| f.id == u16_at(p, 4)),
            LOG_ENTRY => self.list.is_some() || self.fetch.as_ref().is_some_and(|f| f.check.is_some()),
            _ => false,
        }
    }

    /// A message from the vehicle.
    pub fn on_frame(&mut self, id: u32, p: &[u8], now: Instant) {
        match id {
            LOG_ENTRY => {
                // time_utc, size, id, num_logs, last_log_num
                let (time_utc, size, place, num, last) =
                    (u32_at(p, 0), u32_at(p, 4), u16_at(p, 8), u16_at(p, 10), u16_at(p, 12));
                if let Some(Fetch { id, check: Some((_, _, answer)), .. }) = &mut self.fetch {
                    if place == *id || num == 0 {
                        answer.get_or_insert((num, size, time_utc));
                    }
                    return;
                }
                let Some(l) = &mut self.list else { return };
                l.last_rx = Some(now);
                if num == 0 {
                    l.last = Some(0);
                    return;
                }
                l.last = Some(last);
                l.num = num;
                if place >= 1 && place <= last {
                    l.got.insert(place, LogEntry { id: place, time_utc, size, path: String::new() });
                }
            }
            LOG_DATA => {
                let Some(f) = &mut self.fetch else { return };
                // ofs, id, count, data[90]
                if u16_at(p, 4) != f.id {
                    return;
                }
                let count = (byte(p, 6) as usize).min(CHUNK as usize);
                let data: Vec<u8> = (0..count).map(|i| byte(p, 7 + i)).collect();
                f.take(u32_at(p, 0) as u64, &data, now);
            }
            STATUSTEXT => {
                let Some(e) = &mut self.erase else { return };
                match status_text(p).as_str() {
                    "Chip erase started" => e.started = true,
                    "Chip erase complete" => e.done = true,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// What to send now, given the shared state (which it updates).
    pub fn step(&mut self, sh: &mut Downloads, now: Instant) -> Vec<Msg> {
        let mut out = Vec::new();
        if let Some(discard) = sh.cancel.take() {
            self.cancel(sh, discard, &mut out);
            return out;
        }
        // The vehicle answers nothing while armed: what is under way waits, its time armed
        // no try lost.
        if sh.armed {
            if let Some(l) = &mut self.list {
                l.asked = now;
                l.last_rx = None;
            }
            if let Some(f) = &mut self.fetch {
                f.last_new = now;
                if let Some(a) = &mut f.asked {
                    a.at = now;
                }
                f.last_rx = now;
                if let Some((at, _, _)) = &mut f.check {
                    *at = now;
                }
            }
            if let Some(e) = &mut self.erase {
                e.sent = now;
            }
            return out;
        }
        self.step_list(sh, now, &mut out);
        if self.list.is_none() {
            if self.fetch.is_none() {
                self.step_erase(sh, now, &mut out);
            }
            if self.erase.is_none() && self.list.is_none() {
                self.step_fetch(sh, now, &mut out);
            }
        }
        let idle = self.list.is_none() && self.fetch.is_none() && self.erase.is_none();
        if idle && self.to_end && !sh.busy() {
            self.to_end = false;
            out.push(Msg::End);
        }
        out
    }

    fn step_list(&mut self, sh: &mut Downloads, now: Instant, out: &mut Vec<Msg>) {
        if sh.want_list && self.fetch.is_none() && self.erase.is_none() {
            sh.want_list = false;
            sh.listing = true;
            sh.list_note = None;
            self.list = Some(Listing { asked: now, tries: 1, last: None, num: 0, got: BTreeMap::new(), last_rx: None });
            self.to_end = true;
            out.push(Msg::List(0, u16::MAX));
            return;
        }
        let Some(l) = &mut self.list else { return };
        let complete = match l.last {
            Some(0) => true,
            Some(last) => (1..=last).all(|i| l.got.contains_key(&i)),
            None => false,
        };
        if !complete {
            // Entries come one after another: past a quiet spell, the rest are asked again.
            let wait = if l.last_rx.is_some() { QUIET_MAX / 2 } else { ANSWER_WAIT };
            if now.duration_since(l.last_rx.unwrap_or(l.asked)) < wait {
                return;
            }
            if l.tries < TRIES {
                let first = (1..=l.last.unwrap_or(u16::MAX)).find(|i| !l.got.contains_key(i)).unwrap_or(1);
                l.tries += 1;
                l.asked = now;
                l.last_rx = None;
                out.push(Msg::List(first, l.last.unwrap_or(u16::MAX)));
                return;
            }
        }
        let l = self.list.take().expect("listing");
        sh.listing = false;
        sh.dir = None;
        if l.last.is_none() {
            sh.list_note = Some(
                "The vehicle didn't answer LOG_REQUEST_LIST. ArduPilot lists its logs only while disarmed.".into(),
            );
            return;
        }
        if !complete {
            sh.list_note =
                Some("Some logs didn't list (the link lost their entries): Refresh list to try again.".into());
        }
        self.counted = (l.num, l.last.unwrap_or(0));
        sh.entries = Some(l.got.into_values().collect());
    }

    fn step_erase(&mut self, sh: &mut Downloads, now: Instant, out: &mut Vec<Msg>) {
        if sh.erase && self.erase.is_none() {
            sh.erase = false;
            sh.deleting = true;
            sh.list_note = None;
            self.erase = Some(Erasing { sent: now, tries: 1, started: false, done: false });
            self.to_end = true;
            out.push(Msg::Erase);
            return;
        }
        let Some(e) = &mut self.erase else { return };
        if !e.started && !e.done && now.duration_since(e.sent) >= ANSWER_WAIT * 2 {
            if e.tries < 3 {
                e.tries += 1;
                e.sent = now;
                out.push(Msg::Erase);
                return;
            }
            self.erase = None;
            sh.deleting = false;
            sh.list_note =
                Some("The vehicle didn't start erasing (it says \"Chip erase started\" when it does).".into());
            return;
        }
        if !e.done && now.duration_since(e.sent) < ERASE_WAIT {
            return;
        }
        // Done (or taking too long to say so): the list as it is now. Listed here, so the
        // note isn't cleared as the listing starts.
        let note = (!e.done).then(|| "The vehicle didn't say the erase was complete.".to_string());
        self.erase = None;
        sh.deleting = false;
        sh.entries = None;
        sh.want_list = true;
        self.step_list(sh, now, out);
        sh.list_note = note;
    }

    fn step_fetch(&mut self, sh: &mut Downloads, now: Instant, out: &mut Vec<Msg>) {
        if self.fetch.is_none() {
            let Some(i) = sh.jobs.iter().position(|j| j.status == Status::Queued) else { return };
            match start(&sh.jobs[i], i, now) {
                Ok(f) => {
                    out.push(Msg::List(f.id, f.id));
                    self.fetch = Some(f);
                    self.to_end = true;
                    return;
                }
                Err(e) => {
                    sh.jobs[i].status = Status::Failed(e);
                    return;
                }
            }
        }
        let f = self.fetch.as_mut().expect("a fetch");
        let since = now.duration_since(f.rate_mark.0);
        if since >= Duration::from_millis(500) {
            let r = f.got.saturating_sub(f.rate_mark.1) as f64 * CHUNK as f64 / since.as_secs_f64();
            f.rate = if f.rate == 0.0 { r } else { 0.5 * f.rate + 0.5 * r };
            f.rate_mark = (now, f.got);
        }
        sh.jobs[f.job].status = Status::Running { done: (f.got * CHUNK).min(f.size), size: f.size, rate: f.rate };
        let failed = |engine: &mut Engine, sh: &mut Downloads, why: String, out: &mut Vec<Msg>| {
            let f = engine.fetch.take().expect("a fetch");
            sh.jobs[f.job].status = Status::Failed(why);
            out.push(Msg::End);
            engine.disk.push(Disk::Keep(f));
        };
        if let Some(e) = f.write_err.clone() {
            return failed(self, sh, format!("can't write the download: {e}"), out);
        }
        // The list as it was when listed? A log's place moves when a full chip overwrote its
        // oldest; the newest log may have grown (or been given its time) since.
        if let Some((at, tries, answer)) = f.check {
            let (listed, last) = self.counted;
            let newest = f.id == last;
            let e = &sh.jobs[f.job].entry;
            match answer {
                Some((num, size, time)) => {
                    let same = num == listed
                        && (time == e.time_utc || (newest && e.time_utc == 0))
                        && (size == e.size || (newest && size > e.size));
                    if !same {
                        return failed(
                            self,
                            sh,
                            "the vehicle's list of logs changed since it was listed (a full flash chip overwrites \
                             its oldest log): Refresh list, and download again"
                                .into(),
                            out,
                        );
                    }
                    if size as u64 > f.listed {
                        // The newest log grew since: its end is further on, and the piece
                        // that held the old end had only part of what is there now.
                        if let Some(end) = f.end.take() {
                            f.unmark(end / CHUNK);
                        }
                        // Kept for the size listed now, which a list refreshed shows.
                        f.size = size as u64;
                        f.listed = size as u64;
                        f.got = f.count();
                        sh.jobs[f.job].entry.size = size;
                    }
                    f.check = None;
                }
                None if now.duration_since(at) < ANSWER_WAIT => return,
                None if tries < TRIES => {
                    f.check = Some((now, tries + 1, None));
                    out.push(Msg::List(f.id, f.id));
                    return;
                }
                None => return failed(self, sh, "the vehicle didn't answer (download again to go on)".into(), out),
            }
        }
        if now.duration_since(f.saved) >= SAVE_EVERY {
            f.saved = now;
            self.disk.push(Disk::Save);
        }
        // The request under way: until all it asked for came, or the vehicle ended it, or
        // it went quiet.
        if let Some(a) = &f.asked {
            let all = (a.from..a.to.min(f.pieces())).all(|b| f.has(b));
            let quiet = if a.answered {
                now.duration_since(f.last_rx) >= f.quiet()
            } else {
                now.duration_since(a.at) >= ANSWER_WAIT
            };
            if !(all || a.ended || quiet) {
                return;
            }
            f.unanswered = if a.answered { 0 } else { f.unanswered + 1 };
            f.asked = None;
        }
        let Some((first, run)) = f.first_gap() else {
            let f = self.fetch.take().expect("a fetch");
            let path = sh.jobs[f.job].path.clone();
            self.disk.push(Disk::Finish(f, path));
            return;
        };
        if f.unanswered > TRIES {
            return failed(self, sh, "the vehicle didn't answer (download again to go on)".into(), out);
        }
        if now.duration_since(f.last_new) > STALL {
            return failed(self, sh, "the vehicle stopped sending (download again to go on from here)".into(), out);
        }
        // To the end while the end isn't known (where it is comes with the last piece),
        // otherwise just the missing run.
        let count = if f.end.is_none() && first + run >= f.pieces() { u32::MAX } else { (run * CHUNK) as u32 };
        let ofs = (first * CHUNK).min(u32::MAX as u64) as u32;
        f.asked = Some(Asked { at: now, from: first, to: first + run, answered: false, ended: false });
        out.push(Msg::Data { id: f.id, ofs, count });
    }

    fn cancel(&mut self, sh: &mut Downloads, discard: bool, out: &mut Vec<Msg>) {
        let mut stopped = Vec::new();
        if let Some(f) = self.fetch.take() {
            sh.jobs[f.job].status = Status::Stopped { kept: !discard };
            stopped.push(f.job);
            if !discard {
                self.disk.push(Disk::Keep(f));
            }
        }
        for (i, j) in sh.jobs.iter_mut().enumerate() {
            if j.status == Status::Queued {
                j.status = Status::Stopped { kept: !discard && part_paths(&j.path).0.exists() };
                stopped.push(i);
            }
        }
        if discard {
            for i in stopped {
                let (part, blocks) = part_paths(&sh.jobs[i].path);
                self.disk.extend([Disk::Remove(part), Disk::Remove(blocks)]);
            }
        }
        if self.list.take().is_some() {
            sh.listing = false;
        }
        sh.want_list = false;
        // An erase under way goes on on the vehicle; only the waiting for it stops.
        if self.erase.take().is_some() {
            sh.deleting = false;
            sh.entries = None;
        }
        sh.erase = false;
        self.to_end = false;
        out.push(Msg::End);
    }

    /// The link is back after it was cut: what was asked may be lost, so it is asked
    /// again.
    pub fn reconnected(&mut self, now: Instant) {
        if let Some(l) = &mut self.list {
            l.asked = now - ANSWER_WAIT;
            l.last_rx = None;
        }
        if let Some(f) = &mut self.fetch {
            f.asked = None;
            f.last_new = now;
            f.last_rx = now;
            // The entry asked for again before the download: asked again now.
            if let Some((at, _, None)) = &mut f.check {
                *at = now - ANSWER_WAIT;
            }
        }
    }

    /// The link ended: what came is kept, to go on from.
    pub fn stop(&mut self, sh: &mut Downloads, why: &str) {
        if let Some(f) = self.fetch.take() {
            sh.jobs[f.job].status = Status::Failed(format!("{why} (download again to go on from here)"));
            self.disk.push(Disk::Keep(f));
        }
        for j in &mut sh.jobs {
            if j.status == Status::Queued {
                j.status = Status::Failed(why.to_string());
            }
        }
        if self.list.take().is_some() {
            sh.listing = false;
        }
        if self.erase.take().is_some() {
            sh.deleting = false;
        }
        sh.erase = false;
    }

    /// Do the disk work decided since the last call, with nothing locked: the downloads
    /// that ended, with how.
    pub fn disk(&mut self) -> Vec<(usize, Status)> {
        let mut ended = Vec::new();
        for d in std::mem::take(&mut self.disk) {
            match d {
                Disk::Save => {
                    if let Some(f) = &mut self.fetch {
                        if let Err(e) = f.save() {
                            f.write_err.get_or_insert(e);
                        }
                    }
                }
                Disk::Finish(f, path) => {
                    let job = f.job;
                    ended.push((job, finish(f, &path).map_or_else(Status::Failed, Status::Done)));
                }
                Disk::Keep(mut f) => {
                    let _ = f.save();
                }
                Disk::Remove(p) => {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        ended
    }
}

fn start(j: &Job, job: usize, now: Instant) -> Result<Fetch, String> {
    let (part, blocks_path) = part_paths(&j.path);
    if let Some(dir) = j.path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let listed = j.entry.size as u64;
    // What an earlier attempt left: its pieces, if it was of a log listed at this size.
    // Its end too, once known: else the pieces past a short last one would be asked for
    // again, and the end taken from the empty answer, whole pieces past the log's.
    let mut have = Vec::new();
    let mut end = None;
    if let (Ok(b), true) = (std::fs::read(&blocks_path), part.exists()) {
        let word = |i: usize| u64::from_le_bytes(b[4 + 8 * i..12 + 8 * i].try_into().unwrap());
        if b.len() >= 20 && &b[..4] == BLOCKS_MAGIC && word(0) == listed {
            end = Some(word(1)).filter(|&e| e != u64::MAX && e <= listed);
            have = b[20..].as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).collect();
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
        size: end.unwrap_or(listed),
        end,
        file,
        part,
        blocks_path,
        listed,
        have,
        got: 0,
        pending: (0, Vec::new()),
        write_err: None,
        asked: None,
        check: Some((now, 1, None)),
        unanswered: 0,
        last_rx: now,
        last_new: now,
        gap: None,
        saved: now,
        rate_mark: (now, 0),
        rate: 0.0,
    };
    f.got = f.count();
    f.rate_mark.1 = f.got;
    Ok(f)
}

/// A complete download: cut to the log's end and moved into place. Its pieces file goes.
fn finish(mut f: Fetch, path: &Path) -> Result<PathBuf, String> {
    let io = |e: std::io::Error| format!("can't write the download: {e}");
    f.flush().map_err(|e| format!("can't write the download: {e}"))?;
    f.file.set_len(f.size).map_err(io)?;
    f.file.sync_all().map_err(io)?;
    drop(f.file);
    let to = free_path(path);
    std::fs::rename(&f.part, &to).map_err(io)?;
    let _ = std::fs::remove_file(&f.blocks_path);
    Ok(to)
}

/// A vehicle's Block logger, as `AP_Logger_MAVLinkLogTransfer.cpp` behaves, for tests here
/// and of the link: one transfer at a time (a request during one is dropped), listing one
/// entry and streaming `per_tick` LOG_DATA a tick, sizes in whole 512-byte pages (504 bytes
/// of a log each, less a 16-byte header at the start), and a link that loses `loss` of the
/// messages each way.
#[cfg(test)]
pub(crate) mod sim {
    use super::*;

    pub struct Vehicle {
        pub logs: Vec<Vec<u8>>,
        pub armed: bool,
        pub per_tick: usize,
        pub loss: f64,
        rng: u64,
        listing: Option<(u16, u16)>,
        sending: Option<(u16, u64, u64)>,
        /// What was asked of it, in order (dropped requests too).
        pub heard: Vec<Msg>,
        pub erased: bool,
        /// LOG_DATA at these offsets is lost, once each.
        pub drop_data: Vec<u64>,
        /// LOG_ENTRY of these places is lost, every time.
        pub drop_entries: Vec<u16>,
        /// An erase says it started, never that it is complete.
        pub erase_quiet: bool,
    }

    impl Vehicle {
        pub fn new(logs: Vec<Vec<u8>>) -> Vehicle {
            Vehicle {
                logs,
                armed: false,
                per_tick: 20,
                loss: 0.0,
                rng: 1,
                listing: None,
                sending: None,
                heard: Vec::new(),
                erased: false,
                drop_data: Vec::new(),
                drop_entries: Vec::new(),
                erase_quiet: false,
            }
        }

        fn lost(&mut self) -> bool {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            (self.rng % 10_000) as f64 / 10_000.0 < self.loss
        }

        /// A log's listed size: whole pages.
        pub fn listed(&self, i: usize) -> u32 {
            let n = self.logs[i].len() as u64 + 16;
            (n.div_ceil(504) * 504 - 16) as u32
        }

        pub fn hear(&mut self, m: Msg) {
            if self.lost() {
                return;
            }
            self.heard.push(m.clone());
            if self.armed {
                return;
            }
            let busy = self.listing.is_some() || self.sending.is_some();
            match m {
                Msg::End => {
                    self.listing = None;
                    self.sending = None;
                }
                Msg::Erase => {
                    self.logs.clear();
                    self.erased = true;
                }
                // A request from the same link during a transfer: dropped, no answer.
                _ if busy => {}
                Msg::List(start, end) => {
                    let n = self.logs.len() as u16;
                    self.listing = Some(if n == 0 { (0, 0) } else { (start.max(1), end.min(n)) });
                }
                Msg::Data { id, ofs, count } if id >= 1 && id as usize <= self.logs.len() => {
                    let size = self.listed(id as usize - 1) as u64;
                    let left = size.saturating_sub(ofs as u64).min(count as u64);
                    self.sending = Some((id, ofs as u64, left));
                }
                _ => {}
            }
        }

        /// The messages it sends this tick: (id, payload).
        pub fn tick(&mut self) -> Vec<(u32, Vec<u8>)> {
            let mut out = Vec::new();
            if self.armed {
                return out;
            }
            if self.erased {
                self.erased = false;
                let mut p = vec![6u8];
                p.extend(if self.erase_quiet { &b"Chip erase started"[..] } else { b"Chip erase complete" });
                out.push((STATUSTEXT, p));
            }
            if let Some((next, last)) = self.listing {
                let n = self.logs.len() as u16;
                let (size, time) = if next == 0 { (0, 0) } else { (self.listed(next as usize - 1), 1_766_000_000) };
                let mut p = (time + next as u32).to_le_bytes().to_vec();
                p.extend(size.to_le_bytes());
                p.extend(next.to_le_bytes());
                p.extend(n.to_le_bytes());
                p.extend(last.to_le_bytes());
                self.listing = (next < last).then_some((next + 1, last));
                if !self.lost() && !self.drop_entries.contains(&next) {
                    out.push((LOG_ENTRY, p));
                }
            }
            for _ in 0..self.per_tick {
                let Some((id, ofs, left)) = self.sending else { break };
                let log = &self.logs[id as usize - 1];
                // Past the log's own end, the pages hold nothing of it (a read there fails,
                // and is sent as no bytes).
                let real = (log.len() as u64).saturating_sub(ofs).min(left.min(CHUNK)) as usize;
                let data = &log[(ofs as usize).min(log.len())..(ofs as usize).min(log.len()) + real];
                let mut p = (ofs as u32).to_le_bytes().to_vec();
                p.extend(id.to_le_bytes());
                p.push(real as u8);
                let mut d = data.to_vec();
                d.resize(90, 0);
                p.extend(d);
                let left = left - real as u64;
                self.sending = (real == CHUNK as usize && left > 0).then_some((id, ofs + real as u64, left));
                if let Some(i) = self.drop_data.iter().position(|&o| o == ofs) {
                    self.drop_data.remove(i);
                } else if !self.lost() {
                    out.push((LOG_DATA, p));
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sim::Vehicle;
    use super::*;

    fn log_bytes(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("strake-lr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Steps of 10 ms of the engine and the vehicle, for up to `secs` (of its clock), or
    /// until `done`.
    fn run(
        e: &mut Engine,
        sh: &mut Downloads,
        v: &mut Vehicle,
        now: &mut Instant,
        secs: f64,
        done: impl Fn(&Downloads) -> bool,
    ) {
        let end = *now + Duration::from_secs_f64(secs);
        while *now < end {
            for m in e.step(sh, *now) {
                v.hear(m);
            }
            for (id, p) in v.tick() {
                e.on_frame(id, &p, *now);
            }
            let ended = e.disk();
            sh.ended(ended);
            if done(sh) {
                return;
            }
            *now += Duration::from_millis(10);
        }
    }

    fn listed(v: &mut Vehicle, now: &mut Instant) -> (Engine, Downloads) {
        let mut e = Engine::default();
        let mut sh = Downloads { want_list: true, ..Default::default() };
        run(&mut e, &mut sh, v, now, 60.0, |d| d.entries.is_some() || d.list_note.is_some());
        (e, sh)
    }

    /// Over a link that loses a tenth of the messages each way, the logs list in full and
    /// download exactly, cut at the log's end (not the listed whole pages); then one
    /// LOG_REQUEST_END lets the vehicle log again.
    #[test]
    fn lists_and_downloads_exactly_over_a_lossy_link() {
        let logs = vec![log_bytes(5_000, 1), log_bytes(90 * 40, 2), log_bytes(77, 3)];
        let mut v = Vehicle::new(logs.clone());
        v.loss = 0.1;
        let mut now = Instant::now();
        let (mut e, mut sh) = listed(&mut v, &mut now);
        let entries = sh.entries.clone().expect("listed");
        assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2, 3], "{:?}", sh.list_note);
        assert_eq!(entries[0].size, v.listed(0));
        assert!(sh.list_note.is_none());
        let d = dir("lossy");
        for (i, en) in entries.iter().enumerate() {
            sh.jobs.push(Job::new(en.clone(), d.join(format!("{i}.bin"))));
        }
        run(&mut e, &mut sh, &mut v, &mut now, 600.0, |d| !d.busy());
        for (i, j) in sh.jobs.iter().enumerate() {
            let Status::Done(p) = &j.status else { panic!("{:?}", j.status) };
            assert!(std::fs::read(p).unwrap() == logs[i], "log {} exact", i + 1);
        }
        v.loss = 0.0;
        v.heard.clear();
        run(&mut e, &mut sh, &mut v, &mut now, 1.0, |_| false);
        assert_eq!(v.heard, [Msg::End], "once, at the end");
        // The vehicle never heard a request while a transfer was under way that it would
        // have dropped... except those sent after a quiet spell, which it may drop.
        let _ = std::fs::remove_dir_all(d);
    }

    /// One request out at a time: the next goes only once the last has ended.
    #[test]
    fn one_request_at_a_time() {
        let mut v = Vehicle::new(vec![log_bytes(20_000, 4)]);
        v.per_tick = 5;
        let mut now = Instant::now();
        let (mut e, mut sh) = listed(&mut v, &mut now);
        let d = dir("one");
        sh.jobs.push(Job::new(sh.entries.clone().unwrap()[0].clone(), d.join("a.bin")));
        run(&mut e, &mut sh, &mut v, &mut now, 120.0, |d| !d.busy());
        assert!(matches!(sh.jobs[0].status, Status::Done(_)), "{:?}", sh.jobs[0].status);
        let data = v.heard.iter().filter(|m| matches!(m, Msg::Data { .. })).count();
        assert_eq!(data, 1, "a lossless link needs one request: {:?}", v.heard);
        let i = v.heard.iter().position(|m| matches!(m, Msg::Data { .. })).unwrap();
        assert_eq!(v.heard[i - 1], Msg::List(1, 1), "its entry checked first");
        let _ = std::fs::remove_dir_all(d);
    }

    /// Stopped part way, a download keeps what came, and goes on from there; LOG_REQUEST_END
    /// goes at once, so the vehicle logs again.
    #[test]
    fn a_stopped_download_goes_on_from_where_it_was() {
        let log = log_bytes(30_000, 5);
        let mut v = Vehicle::new(vec![log.clone()]);
        v.per_tick = 3;
        let mut now = Instant::now();
        let (mut e, mut sh) = listed(&mut v, &mut now);
        let d = dir("resume");
        let entry = sh.entries.clone().unwrap()[0].clone();
        sh.jobs.push(Job::new(entry.clone(), d.join("a.bin")));
        run(
            &mut e,
            &mut sh,
            &mut v,
            &mut now,
            30.0,
            |d| matches!(d.jobs[0].status, Status::Running { done, .. } if done > 10_000),
        );
        sh.cancel = Some(false);
        v.heard.clear();
        run(&mut e, &mut sh, &mut v, &mut now, 0.5, |_| false);
        assert_eq!(v.heard.first(), Some(&Msg::End));
        assert_eq!(sh.jobs[0].status, Status::Stopped { kept: true });
        assert!(part_paths(&d.join("a.bin")).0.exists());
        // Again: from where it was.
        v.heard.clear();
        sh.jobs.push(Job::new(entry, d.join("a.bin")));
        run(&mut e, &mut sh, &mut v, &mut now, 60.0, |d| !d.busy());
        let Status::Done(p) = &sh.jobs[1].status else { panic!("{:?}", sh.jobs[1].status) };
        assert!(std::fs::read(p).unwrap() == log);
        let Some(Msg::Data { ofs, .. }) = v.heard.iter().find(|m| matches!(m, Msg::Data { .. })) else { panic!() };
        assert!(*ofs >= 10_000, "went on from {ofs}");
        let _ = std::fs::remove_dir_all(d);
    }

    /// Downloads the first job until its end came with piece 10 still missing; then stops
    /// it, keeping what came.
    fn stop_with_a_hole_and_the_end(e: &mut Engine, sh: &mut Downloads, v: &mut Vehicle, now: &mut Instant) {
        v.drop_data = vec![900];
        let fetching_end = |e: &Engine| e.fetch.as_ref().is_some_and(|f| f.end.is_some() && !f.has(10));
        for _ in 0..10_000 {
            for m in e.step(sh, *now) {
                v.hear(m);
            }
            for (id, p) in v.tick() {
                e.on_frame(id, &p, *now);
            }
            let ended = e.disk();
            sh.ended(ended);
            if fetching_end(e) {
                break;
            }
            *now += Duration::from_millis(10);
        }
        assert!(fetching_end(e), "the end came with a hole before it");
        sh.cancel = Some(false);
        run(e, sh, v, now, 0.5, |_| false);
        assert_eq!(sh.jobs[0].status, Status::Stopped { kept: true });
    }

    /// Stopped after the log's short last piece came but with a hole before it, a download
    /// goes on to the log's own end: not padded out to the listed whole pages, nor to the
    /// end of the last piece.
    #[test]
    fn a_resumed_download_keeps_the_logs_end() {
        let log = log_bytes(5_000, 12);
        let mut v = Vehicle::new(vec![log.clone()]);
        assert!(v.listed(0) as usize > log.len() && !log.len().is_multiple_of(90));
        let mut now = Instant::now();
        let (mut e, mut sh) = listed(&mut v, &mut now);
        let d = dir("end");
        let entry = sh.entries.clone().unwrap()[0].clone();
        sh.jobs.push(Job::new(entry.clone(), d.join("a.bin")));
        stop_with_a_hole_and_the_end(&mut e, &mut sh, &mut v, &mut now);
        sh.jobs.push(Job::new(entry, d.join("a.bin")));
        run(&mut e, &mut sh, &mut v, &mut now, 60.0, |d| !d.busy());
        let Status::Done(p) = &sh.jobs[1].status else { panic!("{:?}", sh.jobs[1].status) };
        let got = std::fs::read(p).unwrap();
        assert_eq!(got.len(), log.len());
        assert!(got == log);
        let _ = std::fs::remove_dir_all(d);
    }

    /// The newest log grew after a download of it stopped (the vehicle logged on): the
    /// download goes on past the end it had, to the log's end now.
    #[test]
    fn a_resumed_download_of_a_grown_log_goes_to_its_new_end() {
        let mut v = Vehicle::new(vec![log_bytes(5_000, 17)]);
        let mut now = Instant::now();
        let (mut e, mut sh) = listed(&mut v, &mut now);
        let d = dir("grown");
        let entry = sh.entries.clone().unwrap()[0].clone();
        sh.jobs.push(Job::new(entry.clone(), d.join("a.bin")));
        stop_with_a_hole_and_the_end(&mut e, &mut sh, &mut v, &mut now);
        let grown = log_bytes(7_000, 17);
        v.logs[0] = grown.clone();
        assert!(v.listed(0) > entry.size);
        sh.jobs.push(Job::new(entry, d.join("a.bin")));
        run(&mut e, &mut sh, &mut v, &mut now, 60.0, |d| !d.busy());
        let Status::Done(p) = &sh.jobs[1].status else { panic!("{:?}", sh.jobs[1].status) };
        assert!(std::fs::read(p).unwrap() == grown);
        assert_eq!(sh.jobs[1].entry.size, v.listed(0), "the size as a list refreshed now shows it");
        let _ = std::fs::remove_dir_all(d);
    }

    /// A list that lacks an entry (lost on the link each time) still downloads the logs it
    /// has: the check goes by the vehicle's count of logs, not the list's.
    #[test]
    fn a_list_short_of_an_entry_still_downloads() {
        let logs = vec![log_bytes(1000, 13), log_bytes(2000, 14), log_bytes(3000, 15)];
        let mut v = Vehicle::new(logs.clone());
        v.drop_entries = vec![2];
        let mut now = Instant::now();
        let (mut e, mut sh) = listed(&mut v, &mut now);
        let entries = sh.entries.clone().expect("listed");
        assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), [1, 3]);
        assert!(sh.list_note.as_ref().is_some_and(|n| n.contains("Refresh list")));
        let d = dir("short");
        for en in &entries {
            sh.jobs.push(Job::new(en.clone(), d.join(format!("{}.bin", en.id))));
        }
        run(&mut e, &mut sh, &mut v, &mut now, 60.0, |d| !d.busy());
        for (j, i) in sh.jobs.iter().zip([0, 2]) {
            let Status::Done(p) = &j.status else { panic!("{:?}", j.status) };
            assert!(std::fs::read(p).unwrap() == logs[i]);
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// An erase the vehicle never says is complete: listed again after the wait, and the
    /// note says so while the list comes and after.
    #[test]
    fn an_erase_with_no_end_keeps_its_note() {
        let mut v = Vehicle::new(vec![log_bytes(1000, 16)]);
        v.erase_quiet = true;
        let mut now = Instant::now();
        let (mut e, mut sh) = listed(&mut v, &mut now);
        sh.erase = true;
        run(&mut e, &mut sh, &mut v, &mut now, 200.0, |d| d.listing);
        let note = Some("The vehicle didn't say the erase was complete.".to_string());
        assert_eq!(sh.list_note, note);
        run(&mut e, &mut sh, &mut v, &mut now, 10.0, |d| !d.busy());
        assert_eq!(sh.entries, Some(Vec::new()));
        assert_eq!(sh.list_note, note);
    }

    /// A log's place moved since it was listed (the chip full, its oldest log overwritten):
    /// the download fails, to be listed again, rather than saving another log under its name.
    #[test]
    fn a_changed_list_fails_the_download() {
        let mut v = Vehicle::new(vec![log_bytes(1000, 9), log_bytes(2000, 10), log_bytes(3000, 11)]);
        let mut now = Instant::now();
        let (mut e, mut sh) = listed(&mut v, &mut now);
        let d = dir("shift");
        sh.jobs.push(Job::new(sh.entries.clone().unwrap()[1].clone(), d.join("b.bin")));
        // The oldest overwritten: log 2 is now in place 1, log 3 in place 2.
        v.logs.remove(0);
        run(&mut e, &mut sh, &mut v, &mut now, 10.0, |d| !d.busy());
        let Status::Failed(why) = &sh.jobs[0].status else { panic!("{:?}", sh.jobs[0].status) };
        assert!(why.contains("Refresh list"), "{why}");
        assert!(!v.heard.iter().any(|m| matches!(m, Msg::Data { .. })), "nothing downloaded");
        assert_eq!(v.heard.last(), Some(&Msg::End));
        // Listed again, the same log downloads.
        sh.want_list = true;
        run(&mut e, &mut sh, &mut v, &mut now, 10.0, |d| d.entries.is_some() && !d.busy());
        sh.jobs.push(Job::new(sh.entries.clone().unwrap()[0].clone(), d.join("b.bin")));
        run(&mut e, &mut sh, &mut v, &mut now, 30.0, |d| !d.busy());
        let Status::Done(p) = &sh.jobs[1].status else { panic!("{:?}", sh.jobs[1].status) };
        assert!(std::fs::read(p).unwrap() == log_bytes(2000, 10));
        let _ = std::fs::remove_dir_all(d);
    }

    /// No logs: an empty list. Erase: LOG_ERASE, and the list again once the vehicle says
    /// it is done.
    #[test]
    fn erase_all_and_list_again() {
        let mut v = Vehicle::new(vec![log_bytes(1000, 6), log_bytes(1000, 7)]);
        let mut now = Instant::now();
        let (mut e, mut sh) = listed(&mut v, &mut now);
        assert_eq!(sh.entries.as_ref().map(Vec::len), Some(2));
        sh.erase = true;
        run(&mut e, &mut sh, &mut v, &mut now, 10.0, |d| d.entries.as_ref().is_some_and(Vec::is_empty));
        assert_eq!(sh.entries, Some(Vec::new()), "{:?}", sh.list_note);
        assert!(v.heard.contains(&Msg::Erase));
        assert!(!sh.busy());
    }

    /// Armed, nothing is asked (the vehicle would refuse it); disarmed, the listing goes on.
    #[test]
    fn nothing_is_asked_while_armed() {
        let mut v = Vehicle::new(vec![log_bytes(1000, 8)]);
        let mut e = Engine::default();
        let mut sh = Downloads { want_list: true, armed: true, ..Default::default() };
        let mut now = Instant::now();
        run(&mut e, &mut sh, &mut v, &mut now, 30.0, |_| false);
        assert!(v.heard.is_empty());
        assert!(sh.want_list, "still to do");
        sh.armed = false;
        run(&mut e, &mut sh, &mut v, &mut now, 10.0, |d| d.entries.is_some());
        assert_eq!(sh.entries.as_ref().map(Vec::len), Some(1));
    }

    /// Payloads as the MAVLink definitions lay them out, read back by field name.
    #[test]
    fn messages_encode_as_the_definitions_lay_them_out() {
        let d = tlog::Dialect::bundled();
        let msgs = [
            Msg::ParamRead("LOG_BACKEND_TYPE"),
            Msg::List(3, 9),
            Msg::Data { id: 7, ofs: 900, count: u32::MAX },
            Msg::Erase,
            Msg::End,
        ];
        let mut dec = tlog::Decoder::new();
        for (k, m) in msgs.iter().enumerate() {
            let (id, p) = m.payload((1, 2));
            let f = tlog::encode(d, id, 200, 155, k as u8, &p).expect("known message");
            dec.push_bytes(&f, 1_000_000 + k as i64, d, |_| {});
        }
        let log = dec.log(d).unwrap();
        let field = |msg: &str, f: &str| -> f64 {
            log.field(&format!("{msg}.{f}")).unwrap_or_else(|| panic!("{msg}.{f}")).1[0]
        };
        assert_eq!(field("PARAM_REQUEST_READ", "param_index"), -1.0);
        assert_eq!(field("PARAM_REQUEST_READ", "target_component"), 2.0);
        assert_eq!((field("LOG_REQUEST_LIST", "start"), field("LOG_REQUEST_LIST", "end")), (3.0, 9.0));
        assert_eq!(field("LOG_REQUEST_DATA", "id"), 7.0);
        assert_eq!(field("LOG_REQUEST_DATA", "ofs"), 900.0);
        assert_eq!(field("LOG_REQUEST_DATA", "count"), u32::MAX as f64);
        assert_eq!(field("LOG_REQUEST_DATA", "target_system"), 1.0);
        assert_eq!(field("LOG_ERASE", "target_component"), 2.0);
        assert_eq!(field("LOG_REQUEST_END", "target_system"), 1.0);
    }
}
