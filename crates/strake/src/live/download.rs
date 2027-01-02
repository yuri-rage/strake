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
//!   which depends on the board ([`LOG_DIRS`]). A board that logs in raw blocks to a flash
//!   chip has no log folder to list: its logs come by LOG_REQUEST instead
//!   ([`super::log_request`], chosen by [`Downloader`]).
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

pub mod params;
pub use params::ParamsState;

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
    pub const INVALID_DATA_SIZE: u8 = 3;
    pub const INVALID_SESSION: u8 = 4;
    pub const NO_SESSIONS: u8 = 5;
    pub const EOF: u8 = 6;
    pub const UNKNOWN_COMMAND: u8 = 7;
    pub const NOT_FOUND: u8 = 10;
}
/// The session listings and deletions use (the server keys sessions by sender as well, so
/// another program's session 0 is another session). Each download has a session of its
/// own (1–255 in turn), so nothing of an earlier one can pass for its bytes.
const SESSION: u8 = 0;
/// Where ArduPilot keeps its logs (`HAL_BOARD_LOG_DIRECTORY`): an SD card or flash
/// filesystem (ChibiOS boards), SITL, Linux boards, and others; tried in this order.
pub const LOG_DIRS: [&str; 5] = ["/APM/LOGS", "logs", "/var/lib/ardupilot/logs", "APM/logs", "/SDCARD/APM/LOGS"];
/// ReadFile requests out at once, at most (the vehicle queues five requests, and drops
/// more; one is left for others).
const READS: f64 = 4.0;
/// Times to try a request (opening a file, listing, deleting) before giving up.
const TRIES: u32 = 8;
/// Blocks at the end of a log fetched by a first, short burst (it stops at the end of the
/// file): it times the link's burst pace without a full burst, which nothing interrupts.
const PROBE: u64 = 16;
/// How long a download may bring nothing new while it asks, before it is given up.
const STALL: Duration = Duration::from_secs(20);
/// How long to wait for an answer to a request (a radio's round trip, an SD card opening
/// the file or reading a folder).
const ANSWER_WAIT: Duration = Duration::from_millis(1500);
/// The shortest and longest a burst may go quiet before it is taken to have ended.
const QUIET_MIN: Duration = Duration::from_millis(250);
const QUIET_MAX: Duration = Duration::from_millis(3000);
/// How often what has arrived is written to disk (and which blocks, for resuming).
const SAVE_EVERY: Duration = Duration::from_secs(2);
/// After the vehicle refuses to open a file (another file open, no session free), how long
/// to wait before asking again: ArduPilot frees a session idle for 3 s.
const BUSY_WAIT: Duration = Duration::from_millis(3500);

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
    /// Bytes of the log received, of how many (its size now: a log still being written is
    /// larger than when listed), and how fast, in bytes a second.
    Running {
        done: u64,
        size: u64,
        rate: f64,
    },
    Done(PathBuf),
    Failed(String),
    /// Stopped; what came is kept, to go on from (unless discarded): whether there is any.
    Stopped {
        kept: bool,
    },
}

/// One log to download, and where to.
#[derive(Clone, Debug)]
pub struct Job {
    pub entry: LogEntry,
    pub path: PathBuf,
    pub status: Status,
    /// Opened in the app once done (so it is opened once, dialog open or not).
    pub opened: bool,
    /// Its end (done or failed) told in a notice, or seen in the dialog.
    pub told: bool,
    /// The link's speeds as the download measured them (kept once it ends).
    pub speeds: Option<Speeds>,
    /// Queued by Download new logs on connecting: not opened when done, and its end told
    /// only if it failed.
    pub auto: bool,
}

impl Job {
    pub fn new(entry: LogEntry, path: PathBuf) -> Self {
        Job { entry, path, status: Status::Queued, opened: false, told: false, speeds: None, auto: false }
    }

    /// Queued by Download new logs on connecting (see [`Job::auto`]).
    pub fn auto(entry: LogEntry, path: PathBuf) -> Self {
        Job { opened: true, auto: true, ..Job::new(entry, path) }
    }
}

/// Where Download new logs on connecting stands, for one connection: the vehicle's logs
/// are listed twice, a few seconds apart, so that a log still being written (it grows in
/// between) is left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Auto {
    #[default]
    Idle,
    /// The first listing, asked for.
    First,
    /// Waiting from then for the second, with the first's logs.
    Wait(Instant, Vec<LogEntry>),
    /// The second listing, asked for.
    Second(Vec<LogEntry>),
    Done,
}

/// The time a name Strake gives a log starts with ([`file_name`]).
fn name_time(name: &str) -> Option<jiff::civil::DateTime> {
    jiff::civil::DateTime::strptime("%Y-%m-%d %H-%M-%S", name.get(..19)?).ok()
}

/// Whether a file of this name and size is the log `e`: its size, and the name Strake gives
/// it ([`file_name`], or `name (2).bin` and on). The name is in local time, so one a time
/// zone apart counts too: whole quarters of an hour, up to 26 hours (UTC−12 to UTC+14).
fn is_log(name: &str, size: u64, e: &LogEntry) -> bool {
    if size != e.size as u64 {
        return false;
    }
    let want = file_name(e);
    let same = |a: &str, b: &str| match (name_time(a), name_time(b)) {
        (Some(x), Some(y)) if a.len() == 19 && b.len() == 19 => {
            let apart = x.duration_since(y).as_secs().abs();
            apart <= 26 * 3600 && apart % 900 == 0
        }
        _ => a == b,
    };
    let stem = |n: &str| n.strip_suffix(".bin").unwrap_or(n).to_string();
    let (name, want) = (stem(name), stem(&want));
    let copy_of = name
        .strip_suffix(')')
        .and_then(|n| n.rsplit_once(" ("))
        .filter(|(_, k)| k.parse::<u32>().is_ok())
        .map(|(first, _)| first);
    same(&name, &want) || copy_of.is_some_and(|n| same(n, &want))
}

/// The logs to download of `now` (the second listing) that a folder holding `present`
/// (each `.bin` file's name and size) doesn't have; with `newer_than` (the files of the
/// vehicle's own folder), only those newer than the newest log there: the last one
/// retrieved from it. A log is there if a file has its size and its name ([`is_log`]). The newest log is left out if it changed
/// since `before` (the first listing): ArduPilot is still writing it; it is returned
/// apart. Newest first.
pub fn missing(
    before: &[LogEntry],
    now: &[LogEntry],
    present: &[(String, u64)],
    newer_than: Option<&[(String, u64)]>,
) -> (Vec<LogEntry>, Option<LogEntry>) {
    let writing = now.last().filter(|n| !before.iter().any(|b| b == *n)).cloned();
    let has = |e: &LogEntry| present.iter().any(|(name, size)| is_log(name, *size, e));
    let newer_only = newer_than.is_some();
    // A file that is one of the vehicle's logs has that log's time, whatever time zone it
    // was named in; any other, the time in its name.
    let newest_there = newer_than
        .unwrap_or_default()
        .iter()
        .filter_map(|(name, size)| match now.iter().find(|e| is_log(name, *size, e)) {
            Some(e) => name_time(&file_name(e)),
            None => name_time(name),
        })
        .max();
    let newer = |e: &LogEntry| match (newest_there, name_time(&file_name(e))) {
        (Some(there), Some(t)) => t > there,
        // (a log without a time can't be placed: it is downloaded)
        _ => true,
    };
    let out = now
        .iter()
        .rev()
        .filter(|e| Some(*e) != writing.as_ref() && !has(e) && (!newer_only || newer(e)))
        .cloned()
        .collect();
    (out, writing)
}

/// Each `.bin` file's name and size in `dir` and its folders, `levels` down.
pub fn present(dir: &Path, levels: u32) -> Vec<(String, u64)> {
    fn walk(dir: &Path, depth: u32, levels: u32, out: &mut Vec<(String, u64)>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Ok(meta) = e.metadata() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            if meta.is_dir() {
                if depth < levels {
                    walk(&e.path(), depth + 1, levels, out);
                }
            } else if name.to_ascii_lowercase().ends_with(".bin") {
                out.push((name, meta.len()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, 0, levels, &mut out);
    out
}

/// How a download is asking for the log: bursts, single reads, or neither (opening it,
/// or waiting).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Method {
    Bursts,
    Reads,
    Other,
}

/// What a download measured of the link, to show on request: each way's speed (bytes a
/// second; None before it was tried), a burst's length, the reads' round trip (seconds)
/// and how many are out at once, the way in use, and the bytes each way brought.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speeds {
    pub bursts: Option<f64>,
    pub burst_len: u64,
    pub reads: Option<f64>,
    pub round_trip: Option<f64>,
    pub window: f64,
    pub using: Method,
    pub by_bursts: u64,
    pub by_reads: u64,
}

/// How the vehicle's logs are reached.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Via {
    /// MAVLink FTP: the log files of an SD card or flash filesystem.
    Ftp,
    /// LOG_REQUEST: a board that logs in raw blocks to a flash chip.
    LogRequest,
}

/// What the app and the link's thread share: the list of the vehicle's logs, the
/// downloads, and what the app asks for.
#[derive(Default, Debug)]
pub struct Downloads {
    /// How the logs are reached, once known (before the first listing).
    pub via: Option<Via>,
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
    /// The app asks to erase every log (LOG_ERASE: a flash chip's logs go all at once).
    pub erase: bool,
    /// A deletion or erase is under way.
    pub deleting: bool,
    /// The vehicle is armed: nothing is downloaded or deleted then.
    pub armed: bool,
    /// Download new logs on connecting, for this connection.
    pub auto: Auto,
    /// The app asks who the vehicle is (AUTOPILOT_VERSION, then the banner), which names
    /// its folder of downloads.
    pub want_board: bool,
    /// Who the vehicle is, once its AUTOPILOT_VERSION (and banner) came.
    pub board: Option<Board>,
    /// The vehicle didn't say (asked three times), or gave no ID.
    pub board_unknown: bool,
    /// The download of the vehicle's parameters.
    pub params: ParamsState,
}

impl Downloads {
    /// Whether the board is known, or known to be unknown: downloads can be placed.
    pub fn board_settled(&self) -> bool {
        self.board.is_some() || self.board_unknown
    }

    /// Where the vehicle's logs go in `dir`: its board's folder ([`Board::path`]), or
    /// `dir` itself when the board isn't known.
    pub fn vehicle_dir(&self, dir: &Path) -> PathBuf {
        match &self.board {
            Some(b) => dir.join(b.path()),
            None => dir.to_path_buf(),
        }
    }

    /// The folders holding this vehicle's logs: those in `dir`, or a folder inside it (the
    /// vehicle types'), that end in its ID's hash (one for each firmware it had); none when
    /// the board isn't known.
    pub fn vehicle_dirs(&self, dir: &Path) -> Vec<PathBuf> {
        let Some(b) = &self.board else { return Vec::new() };
        let tail = format!("-{}", b.hash());
        let dirs = |d: &Path| -> Vec<PathBuf> {
            let Ok(rd) = std::fs::read_dir(d) else { return Vec::new() };
            rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
        };
        let ours = |p: &PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&tail));
        let top = dirs(dir);
        let mut out: Vec<PathBuf> = top.iter().filter(|p| ours(p)).cloned().collect();
        out.extend(top.iter().filter(|p| !ours(p)).flat_map(|p| dirs(p)).filter(ours));
        out
    }
}

/// AUTOPILOT_VERSION's message id.
pub const AUTOPILOT_VERSION: u32 = 148;
/// STATUSTEXT's message id.
pub const STATUSTEXT: u32 = 253;
/// MAV_CMD_DO_SEND_BANNER: the vehicle sends its banner (STATUSTEXT), which names the board.
const DO_SEND_BANNER: u16 = 42428;

/// Who a vehicle is, for naming its folder of downloads: from AUTOPILOT_VERSION, and the
/// banner's line that names the board.
#[derive(Clone, Debug, PartialEq)]
pub struct Board {
    /// The board's unique ID as sent: `uid2` (the MCU's whole ID), else `uid`.
    pub uid: Vec<u8>,
    /// `flight_sw_version`: major, minor, patch, then the release type.
    pub version: u32,
    /// The board's type number (APJ_BOARD_ID: `board_version`'s top half).
    pub apj: u16,
    /// The build target, from the banner (`CubeOrangePlus-bdshot`).
    pub name: Option<String>,
    /// Copter, Plane, Rover…: from the banner's firmware line, else HEARTBEAT's type.
    pub kind: logcore::VehicleType,
}

impl Board {
    /// From an AUTOPILOT_VERSION payload; `None` without an ID.
    pub fn from_version(p: &[u8]) -> Option<Board> {
        let mut b = p.to_vec();
        b.resize(78, 0);
        let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let uid2 = &b[60..78];
        let uid = match uid2.iter().rposition(|&x| x != 0) {
            // A ChibiOS board sends its MCU's 12-byte ID, zeros after: kept whole, though it
            // may itself end in zeros.
            Some(end) if end < 12 => uid2[..12].to_vec(),
            Some(end) => uid2[..=end].to_vec(),
            None if b[8..16].iter().any(|&x| x != 0) => b[8..16].to_vec(),
            None => return None,
        };
        Some(Board {
            uid,
            version: u32_at(16),
            apj: (u32_at(28) >> 16) as u16,
            name: None,
            kind: logcore::VehicleType::Unknown,
        })
    }

    /// The ID as a ChibiOS board's banner shows it (`00200010 04030201 00070605`: each
    /// 4 bytes in reverse), the only way a banner line can be told to be the board's.
    fn banner_id(&self) -> Option<String> {
        (self.uid.len() == 12).then(|| {
            self.uid
                .chunks(4)
                .map(|w| w.iter().rev().map(|x| format!("{x:02X}")).collect::<String>())
                .collect::<Vec<_>>()
                .join(" ")
        })
    }

    /// The board's name, if this banner line is the one with its ID (`CubeOrange 0034…`).
    pub fn name_in(&self, text: &str) -> Option<String> {
        let id = self.banner_id()?;
        let name = text.trim_end_matches('\0').trim().strip_suffix(&id)?.trim();
        (!name.is_empty()).then(|| name.to_string())
    }

    /// The board ID's hash: 8 hex digits, which tell a fleet's vehicles apart.
    pub fn hash(&self) -> String {
        use sha2::Digest;
        sha2::Sha256::digest(&self.uid)[..4].iter().map(|x| format!("{x:02X}")).collect()
    }

    /// The firmware's version: `4.7.3`, with `-dev`, `-alpha`, `-beta` or `-rc` unless a
    /// release.
    pub fn firmware(&self) -> String {
        let [major, minor, patch, kind] = self.version.to_be_bytes();
        let kind = match kind {
            255 => "",
            192..=254 => "-rc",
            128..=191 => "-beta",
            64..=127 => "-alpha",
            _ => "-dev",
        };
        format!("{major}.{minor}.{patch}{kind}")
    }

    /// The folder for its logs: `CubeOrangePlus-bdshot-4.7.3-3A00F12C` (board, firmware,
    /// the ID's hash). Without a name from the banner, the board's type number
    /// (`board140`), or `board` when it has none (SITL).
    pub fn folder(&self) -> String {
        let name = match (&self.name, self.apj) {
            (Some(n), _) => n.clone(),
            (None, 0) => "board".into(),
            (None, n) => format!("board{n}"),
        };
        let name: String =
            name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        format!("{name}-{}-{}", self.firmware(), self.hash())
    }

    /// Where its logs go in the download folder: the vehicle type's folder, then
    /// [`Board::folder`] (`Copter/CubeOrangePlus-bdshot-4.7.3-3A00F12C`); without a type, the
    /// board's folder alone.
    pub fn path(&self) -> PathBuf {
        match self.kind {
            logcore::VehicleType::Unknown => PathBuf::from(self.folder()),
            k => Path::new(k.label()).join(self.folder()),
        }
    }
}

impl Downloads {
    /// Downloads that ended once their files were written ([`Engine::disk`]).
    pub fn ended(&mut self, ended: Vec<(usize, Status)>) {
        for (job, status) in ended {
            if let Some(j) = self.jobs.get_mut(job) {
                j.status = status;
            }
        }
    }

    /// A download, listing or deletion is under way or waiting.
    pub fn busy(&self) -> bool {
        self.want_list || self.working()
    }

    /// Listing, downloading or deleting now (a listing only asked for not counted).
    fn working(&self) -> bool {
        self.listing
            || self.deleting
            || self.erase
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

    /// The same request, in session `s`.
    fn in_session(mut self, s: u8) -> Self {
        self.session = s;
        self
    }

    /// A request naming a path (sent with its NUL, as MAVProxy and Mission Planner do).
    /// Its size is the path's length without a terminating zero (the zero follows in the
    /// payload's padding): ArduPilot before 4.7 refuses any other size.
    fn path(opcode: u8, offset: u32, path: &str) -> Self {
        Packet::new(opcode, offset, path.as_bytes()[..path.len().min(BLOCK as usize - 1)].to_vec())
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
    /// Refused while the vehicle was busy (see [`busy`]): how often, and when to ask anew.
    busy: u32,
    again_at: Option<Instant>,
}

/// Whether an error means the vehicle's FTP is busy with a file of another session (a
/// download of another program, or of Strake's before it reconnected). It frees the file
/// once nothing has been asked of it for 3 s, refusals included, so asking again at once
/// keeps it busy.
fn busy(e: u8) -> bool {
    matches!(e, err::INVALID_SESSION | err::NO_SESSIONS)
}

impl Waiting {
    /// Whether `r` answers it (a reply's sequence number is the request's plus one).
    fn answered_by(&self, r: &Packet) -> bool {
        r.req_opcode == self.pkt.opcode && r.seq == self.pkt.seq.wrapping_add(1)
    }

    /// Refused as busy: asked anew after a wait. False once refused too often.
    fn wait_busy(&mut self, now: Instant) -> bool {
        self.busy += 1;
        self.again_at = Some(now + BUSY_WAIT);
        self.busy <= TRIES
    }

    /// Unanswered for too long: sent again as it was (the server answers a repeat with the
    /// reply it had). False once tried too often.
    fn retry(&mut self, now: Instant, out: &mut Vec<Request>) -> bool {
        if self.again_at.is_some() {
            return true;
        }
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
    /// A folder the vehicle refused to list for a reason other than its not being there,
    /// and the error.
    refused: Option<(usize, u8)>,
}

/// What a download is doing.
enum Phase {
    /// To open the file (again), from this time.
    Closed(Instant),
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
    /// Its session (0 before the first open), and whether the file is open in it: only
    /// then are bursts' and reads' answers in that session its bytes.
    session: u8,
    open: bool,
    /// Times the file was asked to be opened while the vehicle was busy.
    busy: u32,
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
    /// When a block not had before last arrived (or the download last waited while armed).
    /// Past [`STALL`] the download fails; the time spent opening the file doesn't count.
    last_new: Instant,
    /// Since when the file has been opened (at the start, after the session ended, after the
    /// link reconnected), busy waits included: none once it is open.
    opening: Option<Instant>,
    /// Bursts: the time between their packets, smoothed (their pace; None before a burst
    /// has sent two), packets a burst sends (learned from one that says it is complete:
    /// 2000, or 500 on older firmware), and the block the one under way started at.
    gap: Option<f64>,
    /// Blocks not had before that bursts brought, and that reads did (this time).
    new_by: (u64, u64),
    /// The burst under way: when its first packet came, and packets since.
    burst_rx: Option<(Instant, u64)>,
    burst_len: u64,
    burst_from: u64,
    /// Reads: their round trip, smoothed, and its variation (seconds; None before one is
    /// answered); how many are out at once (more while they are answered, half after one
    /// is lost); the next block to consider reading; blocks a second they bring (None
    /// before measured), and since when (and from how many blocks) it is being measured.
    srtt: Option<f64>,
    rttvar: f64,
    window: f64,
    read_from: u64,
    read_rate: Option<f64>,
    read_mark: (Instant, u64),
    saved: Instant,
    /// For the rate: blocks a moment ago, and when.
    rate_mark: (Instant, u64),
    rate: f64,
}

impl Fetch {
    fn speeds(&self) -> Speeds {
        Speeds {
            bursts: self.gap.filter(|&g| g > 0.0).map(|g| BLOCK as f64 / g),
            burst_len: self.burst_len,
            reads: self.reads_pace().map(|r| r * BLOCK as f64),
            round_trip: self.srtt,
            window: self.window,
            using: match self.phase {
                Phase::Burst { .. } => Method::Bursts,
                Phase::Reads(_) => Method::Reads,
                _ => Method::Other,
            },
            by_bursts: self.new_by.0 * BLOCK,
            by_reads: self.new_by.1 * BLOCK,
        }
    }

    fn pace(&self) -> Pace {
        Pace {
            gap: self.gap,
            burst_len: self.burst_len,
            srtt: self.srtt,
            rttvar: self.rttvar,
            window: self.window,
            read_rate: self.read_rate,
        }
    }

    fn set_pace(&mut self, p: Pace) {
        (self.gap, self.burst_len, self.srtt, self.rttvar) = (p.gap, p.burst_len, p.srtt, p.rttvar);
        (self.window, self.read_rate) = (p.window, p.read_rate);
    }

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

    /// The file is `size` long now. If it grew (the vehicle still writes it), the block its
    /// old end was in had only part of what is there now: it is missing again.
    fn resize(&mut self, size: u64) {
        let b = self.size / BLOCK;
        if size > self.size && !self.size.is_multiple_of(BLOCK) && self.has(b) {
            self.have[(b / 64) as usize] &= !(1 << (b % 64));
            self.got = self.got.saturating_sub(1);
        }
        self.size = size;
    }

    fn count(&self) -> u64 {
        let n = self.blocks();
        let whole = (n / 64) as usize;
        let mut c: u64 = self.have.iter().take(whole).map(|w| w.count_ones() as u64).sum();
        if !n.is_multiple_of(64) {
            c += self.have.get(whole).map_or(0, |w| (w & ((1u64 << (n % 64)) - 1)).count_ones() as u64);
        }
        c
    }

    /// The first block from `b` on that is had (`had`) or missing, or the number of blocks
    /// if none is: a word at a time.
    fn next(&self, b: u64, had: bool) -> u64 {
        let n = self.blocks();
        let mut b = b;
        while b < n {
            let w = self.have.get((b / 64) as usize).copied().unwrap_or(0);
            let w = if had { w } else { !w } >> (b % 64);
            if w != 0 {
                return (b + w.trailing_zeros() as u64).min(n);
            }
            b = (b / 64 + 1) * 64;
        }
        n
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
        crate::util::write_atomic(&self.blocks_path, &out).map_err(|e| e.to_string())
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
        self.resize(self.size.max(ofs + n));
        // A burst's pace: its time so far over its packets (packets come in clumps over
        // TCP, so the time between two says little).
        if let Phase::Burst { answered, .. } = &mut self.phase {
            match (*answered, &mut self.burst_rx) {
                (true, Some((first, n))) => {
                    *n += 1;
                    self.gap = Some(now.duration_since(*first).as_secs_f64() / (*n - 1) as f64);
                }
                _ => self.burst_rx = Some((now, 1)),
            }
            *answered = true;
        }
        self.last_rx = now;
        if !self.mark(ofs / BLOCK) {
            return;
        }
        self.got += 1;
        self.last_new = now;
        if matches!(self.phase, Phase::Burst { .. }) {
            self.new_by.0 += 1;
        } else {
            self.new_by.1 += 1;
        }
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

    /// The file is to be opened again, in a new session.
    fn reopen(&mut self, now: Instant) {
        self.open = false;
        self.phase = Phase::Closed(now);
        self.opening.get_or_insert(now);
    }

    /// Opened: the time it took (waits while the vehicle was busy, a reconnection) is
    /// left out of the stall clock, which counts only time spent asking for data.
    fn opened(&mut self, now: Instant) {
        self.open = true;
        if let Some(t) = self.opening.take() {
            self.last_new = (self.last_new + now.duration_since(t)).min(now);
        }
    }

    /// The first missing block, how many follow it missing, and whether all after it are.
    fn first_gap(&self) -> Option<(u64, u64, bool)> {
        let n = self.blocks();
        let first = Some(self.next(0, false)).filter(|&b| b < n)?;
        let run = self.next(first, true) - first;
        Some((first, run, first + run == n))
    }

    /// How long a burst may go quiet before it is taken to have ended: ten packets' time
    /// at its pace, within limits.
    fn quiet(&self) -> Duration {
        Duration::from_secs_f64(self.gap.unwrap_or(0.01) * 10.0).clamp(QUIET_MIN, QUIET_MAX)
    }

    /// A read's round trip, measured (only from reads answered the first time asked).
    fn rtt_sample(&mut self, s: f64) {
        match self.srtt {
            None => (self.srtt, self.rttvar) = (Some(s), s / 2.0),
            Some(r) => {
                self.rttvar = 0.75 * self.rttvar + 0.25 * (r - s).abs();
                self.srtt = Some(0.875 * r + 0.125 * s);
            }
        }
    }

    /// How long to wait for a read's answer before asking again: as TCP does, and at least
    /// two round trips (with several reads out, the later answers queue behind the earlier
    /// on a slow link).
    fn rto(&self) -> Duration {
        let s = self.srtt.map_or(1.0, |s| (s + 4.0 * self.rttvar).max(2.0 * s));
        Duration::from_secs_f64(s.clamp(0.05, 3.0))
    }

    /// How long to wait for a burst's first packet.
    fn burst_wait(&self) -> Duration {
        self.srtt.map_or(ANSWER_WAIT, |_| (self.rto() * 2).clamp(QUIET_MIN, ANSWER_WAIT))
    }

    /// Whether the missing blocks from `b` on come sooner by a burst from `b` than by
    /// reads: a burst sends everything from `b` on, blocks had included, at its pace (on
    /// a radio without flow control ArduPilot paces it to a third of the link), while
    /// reads ask only for what is missing, a window at a time, at the round trip's pace.
    /// Both are measured as they are used; a burst comes first (most of a log is missing
    /// then), then a window of reads, so that both are known.
    fn prefer_burst(&self, b: u64) -> bool {
        let Some(rate) = self.reads_pace() else { return self.gap.is_none() };
        self.burst_cost(b).is_some_and(|c| c < 1.0 / rate.max(1e-3))
    }

    /// Seconds a block that a burst from `b` brings would cost (the burst's time over the
    /// missing blocks it sends); None before bursts' pace is known.
    fn burst_cost(&self, b: u64) -> Option<f64> {
        let gap = self.gap?;
        let n = self.burst_len.min(self.blocks().saturating_sub(b));
        let useful = (b..b + n).filter(|&k| !self.has(k)).count();
        (useful > 0).then(|| (self.srtt.unwrap_or(0.0) + n as f64 * gap) / useful as f64)
    }

    /// Where the longest run of missing blocks starts.
    fn longest_gap(&self) -> Option<u64> {
        let n = self.blocks();
        let (mut best, mut b) = (None::<(u64, u64)>, 0);
        loop {
            let start = self.next(b, false);
            if start >= n {
                break;
            }
            let end = self.next(start, true);
            if best.is_none_or(|(_, len)| end - start > len) {
                best = Some((start, end - start));
            }
            b = end;
        }
        best.map(|(start, _)| start)
    }

    /// Blocks a second reads bring: as measured, or until it is, a window each round trip.
    fn reads_pace(&self) -> Option<f64> {
        self.read_rate.or(self.srtt.map(|s| self.window / s.max(1e-3)))
    }

    /// The reads' pace, measured over a stretch of at least a quarter second and two round
    /// trips (or at the end of a run of reads, `done`), as blocks gained a second.
    fn measure_reads(&mut self, now: Instant, done: bool) {
        let dt = now.duration_since(self.read_mark.0).as_secs_f64();
        let enough = dt >= 0.25_f64.max(2.0 * self.srtt.unwrap_or(0.0));
        if enough || (done && dt > 0.0 && self.got > self.read_mark.1) {
            let r = (self.got - self.read_mark.1) as f64 / dt;
            self.read_rate = Some(self.read_rate.map_or(r, |old| 0.5 * old + 0.5 * r));
            self.read_mark = (now, self.got);
        }
    }
}

/// Deleting logs: the one asked for now.
struct Deleting {
    id: u16,
    waiting: Waiting,
    /// Its answer: the Nack's error, or 0 for an Ack.
    answer: Option<u8>,
}

/// Disk work decided in [`Engine::step`], done in [`Engine::disk`] once the shared state
/// is no longer locked (the app's window reads it every frame).
enum Disk {
    /// Write what has come of the download under way, to go on from.
    Save,
    /// A download complete: cut, synced and moved to this path (or a free name beside it).
    Finish(Fetch, PathBuf),
    /// A download stopped or failed: what came is written, to go on from.
    Keep(Fetch),
    /// Removed (Stop and discard).
    Remove(PathBuf),
}

/// The FTP client, on the link's thread: frames in ([`Engine::on_frame`]), requests out
/// ([`Engine::step`]), files written after ([`Engine::disk`]).
#[derive(Default)]
pub struct Engine {
    seq: u16,
    /// Sessions of an earlier run reset (once a connection).
    reset: Reset,
    /// The last download's session.
    session: u8,
    list: Option<Listing>,
    fetch: Option<Fetch>,
    delete: Option<Deleting>,
    disk: Vec<Disk>,
    /// The link's pace as the last download measured it: the next starts from it (until
    /// the link reconnects).
    pace: Option<Pace>,
    /// The parameters' download, and what it got, until taken.
    params: Option<params::Fetch>,
    got_params: Option<Vec<params::VehicleParam>>,
}

/// Resetting the sessions of an earlier run, once a connection. Nothing else is asked
/// until it is answered: sent together, a reset arriving after an open (reordered, or
/// sent again when lost) would close the file just opened.
#[derive(Default)]
enum Reset {
    #[default]
    No,
    Asked(Waiting),
    /// Answered (or, after every try, given up on).
    Done,
}

/// What a download learned of the link: bursts' pace and length, reads' round trip, its
/// variation, the window, and reads' pace.
#[derive(Clone, Copy, Debug)]
struct Pace {
    gap: Option<f64>,
    burst_len: u64,
    srtt: Option<f64>,
    rttvar: f64,
    window: f64,
    read_rate: Option<f64>,
}

impl Engine {
    /// A new request: numbered, and sent.
    fn send(&mut self, mut pkt: Packet, now: Instant, out: &mut Vec<Request>) -> Waiting {
        self.seq = self.seq.wrapping_add(1);
        pkt.seq = self.seq;
        out.push(Request(pkt.clone()));
        Waiting { pkt, sent: now, tries: 0, busy: 0, again_at: None }
    }

    /// A request refused as busy, asked anew once its wait is over (a new sequence
    /// number: the vehicle answers a repeat with the reply it had). Whether it was.
    fn ask_again(&mut self, w: &mut Waiting, now: Instant, out: &mut Vec<Request>) -> bool {
        match w.again_at {
            Some(at) if now >= at => {
                let busy = w.busy;
                *w = self.send(w.pkt.clone(), now, out);
                w.busy = busy;
                true
            }
            _ => false,
        }
    }

    /// An FTP packet from the vehicle, addressed to us.
    pub fn on_frame(&mut self, r: &Packet, now: Instant) {
        if !matches!(r.opcode, op::ACK | op::NAK) {
            return;
        }
        if let Some(f) = self.params.as_mut().filter(|f| f.session == r.session) {
            return f.on_frame(r, now);
        }
        // A download's answers come in its session; anything else in another is of an
        // earlier one (a burst still on its way), or someone else's.
        let session = match r.req_opcode {
            op::OPEN_RO | op::BURST | op::READ => self.fetch.as_ref().map(|f| f.session),
            _ => Some(SESSION),
        };
        if session != Some(r.session) {
            return;
        }
        match r.req_opcode {
            op::RESET => {
                if matches!(&self.reset, Reset::Asked(w) if w.answered_by(r)) {
                    self.reset = Reset::Done;
                }
            }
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
                            f.resize(size as u64);
                            f.got = f.count();
                        }
                        f.opened(now);
                        f.phase = Phase::Next;
                    }
                    // Busy: a file still open (older firmware holds one at a time, and one
                    // left open by a program gone is freed once idle for 3 s), or no
                    // session free. Asked again after a wait.
                    Some(err::FAIL | err::INVALID_SESSION | err::NO_SESSIONS) => {
                        f.busy += 1;
                        f.phase = Phase::Closed(now + BUSY_WAIT);
                    }
                    Some(e) => {
                        f.write_err.get_or_insert(format!("the vehicle couldn't open {}: {}", f.remote, describe(e)));
                    }
                }
            }
            op::BURST => {
                let Some(f) = self.fetch.as_mut().filter(|f| f.open) else { return };
                match r.error() {
                    None => f.take(r.offset as u64, &r.data, now),
                    // The file isn't open any more (the session was ended, idle while the
                    // link was out): opened again.
                    Some(e) if e != err::EOF => return f.reopen(now),
                    Some(_) => {
                        // The end of the file, before where it was said to end.
                        let at = r.offset as u64;
                        if at < f.size && (at / BLOCK..f.blocks()).all(|b| !f.has(b)) && at.is_multiple_of(BLOCK) {
                            f.size = at;
                            f.got = f.count();
                        }
                    }
                }
                if r.burst_complete || r.error().is_some() {
                    if let Phase::Burst { .. } = f.phase {
                        // Where a full burst ends: how long bursts are. One that reaches
                        // the end of the file ends there, not at its length: ArduPilot ends
                        // it with an EOF error, and one ending on the last block is not
                        // counted either, for a server that doesn't.
                        let end = r.offset as u64 / BLOCK;
                        let short = end + 1 >= f.blocks();
                        if r.burst_complete && r.error().is_none() && !short && end >= f.burst_from {
                            f.burst_len = end - f.burst_from + 1;
                        }
                        f.phase = Phase::Next;
                    }
                }
            }
            op::READ => {
                let Some(f) = self.fetch.as_mut().filter(|f| f.open) else { return };
                if r.error().is_some_and(|e| e != err::EOF) {
                    return f.reopen(now);
                }
                // The read it answers leaves the window; one answered the first time asked
                // times the round trip, and the window grows.
                if let Phase::Reads(ws) = &mut f.phase {
                    if let Some(i) = ws.iter().position(|w| w.answered_by(r)) {
                        let w = ws.remove(i);
                        if w.tries == 0 {
                            f.rtt_sample(now.duration_since(w.sent).as_secs_f64());
                        }
                        f.window = (f.window + 1.0 / f.window).min(READS);
                        // The end of the file, before where it was said to end.
                        let at = w.pkt.offset as u64;
                        if r.error().is_some() && at < f.size && (at / BLOCK..f.blocks()).all(|b| !f.has(b)) {
                            f.size = at;
                            f.got = f.count();
                        }
                    }
                }
                // Its bytes, by the offset it carries (a late answer's too).
                if r.error().is_none() {
                    f.take(r.offset as u64, &r.data, now);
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
        // Reset before anything is asked: while armed, only before a listing (downloads and
        // deletions wait for the vehicle to disarm).
        let listing = sh.want_list || self.list.is_some();
        // (a deletion under way too: across a reconnection it is asked again, after a reset)
        let work = !sh.delete.is_empty()
            || self.delete.is_some()
            || self.fetch.is_some()
            || sh.jobs.iter().any(|j| j.status == Status::Queued);
        let may = listing || !sh.armed;
        match &mut self.reset {
            Reset::No if may && (listing || work) => {
                let w = self.send(Packet::new(op::RESET, 0, Vec::new()), now, &mut out);
                self.reset = Reset::Asked(w);
                return out;
            }
            Reset::Asked(w) if !may => {
                // Its wait starts again once disarmed: the time armed is no try lost.
                w.sent = now;
                return out;
            }
            Reset::Asked(w) => {
                if w.retry(now, &mut out) {
                    return out;
                }
                self.reset = Reset::Done;
            }
            _ => {}
        }
        self.step_list(sh, now, &mut out);
        if self.list.is_none() && !sh.armed {
            if self.fetch.is_none() {
                self.step_delete(sh, now, &mut out);
            }
            if self.delete.is_none() {
                self.step_fetch(sh, now, &mut out);
            }
        } else if let Some(f) = self.fetch.as_mut() {
            // Armed: nothing more asked; what is on its way is still kept. Decided afresh
            // once disarmed. (A file being opened stays so: its answer may still come.)
            if f.open {
                f.phase = Phase::Next;
            }
            f.last_new = now;
        }
        out
    }

    /// The link is back after it was cut at `cut`: what was asked may be lost with it, and
    /// the vehicle may have restarted. Sessions are reset again, and a download opens its
    /// file again (the time the link was out isn't a stall).
    pub fn reconnected(&mut self, cut: Instant, now: Instant) {
        self.reset = Reset::No;
        self.pace = None;
        // (small enough to start again)
        self.params = None;
        if let Some(f) = &mut self.fetch {
            f.reopen(now);
            f.opening = f.opening.map(|t| t.min(cut));
        }
    }

    /// Do the disk work decided since the last call, with nothing locked: the downloads
    /// that ended, with how (for [`Downloads::ended`]).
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

    /// A new session for a download: the next of 1–255.
    fn new_session(&mut self) -> u8 {
        self.session = self.session % 255 + 1;
        self.session
    }

    /// End a download's session, closing its file on the vehicle.
    fn terminate(&mut self, session: u8, now: Instant, out: &mut Vec<Request>) {
        if session != SESSION {
            self.send(Packet::new(op::TERMINATE, 0, Vec::new()).in_session(session), now, out);
        }
    }

    fn cancel(&mut self, sh: &mut Downloads, discard: bool, now: Instant, out: &mut Vec<Request>) {
        // The downloads stopped now: the one under way and those queued (not those stopped
        // before, whose files are kept to go on from).
        let mut stopped = Vec::new();
        if let Some(f) = self.fetch.take() {
            self.pace = Some(f.pace());
            sh.jobs[f.job].status = Status::Stopped { kept: !discard };
            stopped.push(f.job);
            self.terminate(f.session, now, out);
            if !discard {
                self.disk.push(Disk::Keep(f));
            }
        }
        for (i, j) in sh.jobs.iter_mut().enumerate() {
            if j.status == Status::Queued {
                // (one stopped before was kept)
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
        // A deletion asked for is answered or not: no more after it.
        sh.delete.clear();
    }

    fn step_list(&mut self, sh: &mut Downloads, now: Instant, out: &mut Vec<Request>) {
        if sh.want_list && self.fetch.is_none() && self.delete.is_none() {
            sh.want_list = false;
            sh.listing = true;
            sh.list_note = None;
            let waiting = self.send(Packet::path(op::LIST_TIMED, 0, LOG_DIRS[0]), now, out);
            self.list =
                Some(Listing { dir: 0, timed: true, seen: 0, got: Vec::new(), waiting, answer: None, refused: None });
            return;
        }
        let Some(mut l) = self.list.take() else { return };
        let waits = l.answer.is_none() && l.waiting.again_at.is_some();
        if waits {
            self.ask_again(&mut l.waiting, now, out);
        }
        let l = self.list.insert(l);
        if waits {
            return;
        }
        let ended = match l.next() {
            Next::Busy => {
                l.answer = None;
                if l.waiting.wait_busy(now) {
                    return;
                }
                Err(BUSY.to_string())
            }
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
            Next::NoFolder => Err(match l.refused {
                Some((dir, e)) => {
                    format!("The vehicle refused to list {} ({}, FTP error {e}).", LOG_DIRS[dir], describe(e))
                }
                None => format!(
                    "No log folder on the vehicle (looked in {}). A board that logs in raw blocks to a flash \
                     chip has none: Strake downloads those by LOG_REQUEST when the vehicle reports \
                     LOG_BACKEND_TYPE (Block, not File).",
                    LOG_DIRS.join(", ")
                ),
            }),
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
        if let Some(mut d) = self.delete.take() {
            let waits = d.answer.is_none() && d.waiting.again_at.is_some();
            if waits {
                self.ask_again(&mut d.waiting, now, out);
            }
            let d = self.delete.insert(d);
            if waits {
                return;
            }
            if d.answer.is_some_and(busy) {
                d.answer = None;
                if d.waiting.wait_busy(now) {
                    return;
                }
                sh.list_note = Some(format!("Log {} wasn't deleted: {BUSY}", d.id));
                self.delete = None;
                sh.delete.clear();
                return;
            }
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
                    if let Some(p) = self.pace {
                        f.set_pace(p);
                    }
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
        sh.jobs[f.job].status = Status::Running { done: (f.got * BLOCK).min(f.size), size: f.size, rate: f.rate };
        sh.jobs[f.job].speeds = Some(f.speeds());
        let failed = |engine: &mut Engine, sh: &mut Downloads, why: String, out: &mut Vec<Request>| {
            let f = engine.fetch.take().expect("a fetch");
            sh.jobs[f.job].status = Status::Failed(why);
            engine.terminate(f.session, now, out);
            engine.disk.push(Disk::Keep(f));
        };
        if let Some(e) = f.write_err.clone() {
            let why = if e.starts_with("the vehicle") { e } else { format!("can't write the download: {e}") };
            return failed(self, sh, why, out);
        }
        if now.duration_since(f.saved) >= SAVE_EVERY {
            f.saved = now;
            self.disk.push(Disk::Save);
        }
        // Complete, at the size the vehicle gave when the file was opened.
        if f.open && f.got >= f.blocks() {
            let f = self.fetch.take().expect("a fetch");
            self.pace = Some(f.pace());
            let path = sh.jobs[f.job].path.clone();
            self.terminate(f.session, now, out);
            self.disk.push(Disk::Finish(f, path));
            return;
        }
        let (quiet, start_wait, last_rx) = (f.quiet(), f.burst_wait(), f.last_rx);
        match &mut f.phase {
            Phase::Closed(at) => {
                if now < *at {
                    return;
                }
                if f.busy > TRIES {
                    return failed(self, sh, BUSY.into(), out);
                }
                // The file opened in a new session (the old one, if any, ended first).
                let (old, remote) = (f.session, f.remote.clone());
                self.terminate(old, now, out);
                let session = self.new_session();
                let w = self.send(Packet::path(op::OPEN_RO, 0, &remote).in_session(session), now, out);
                let f = self.fetch.as_mut().expect("a fetch");
                f.session = session;
                f.phase = Phase::Open(w);
                return;
            }
            Phase::Open(w) => {
                if !w.retry(now, out) {
                    return failed(self, sh, "the vehicle didn't answer (download again to go on)".into(), out);
                }
                return;
            }
            Phase::Burst { sent, answered } => {
                let wait = if *answered { quiet } else { start_wait };
                let since = now.duration_since(if *answered { last_rx } else { *sent });
                if since < wait {
                    return;
                }
            }
            // Reads late are asked again without end: stalled, they fail below.
            Phase::Reads(_) => {
                if now.duration_since(f.last_new) <= STALL && self.step_reads(now, out) {
                    return;
                }
            }
            Phase::Next => {}
        }
        let f = self.fetch.as_mut().expect("a fetch");
        if now.duration_since(f.last_new) > STALL {
            return failed(self, sh, "the vehicle stopped sending (download again to go on from here)".into(), out);
        }
        let Some((first, _, _)) = f.first_gap() else {
            // Nothing missing: done at the next step.
            f.phase = Phase::Next;
            return;
        };
        // What brings the missing blocks soonest. Bursts' pace not known yet: a short burst
        // at the end of the log. Reads' pace not known: a window of reads (one answered
        // gives a first guess at it, a window a round trip). Then whichever
        // costs least a block: reads from the first missing block, a burst from it, or a
        // burst from where the longest run of missing blocks starts (leaving holes before
        // it to reads).
        let burst_at = match (f.gap, f.reads_pace()) {
            (None, _) => Some((f.blocks().saturating_sub(PROBE)..f.blocks()).find(|&b| !f.has(b)).unwrap_or(first)),
            (Some(_), None) => None,
            (Some(_), Some(rate)) => {
                let reads = 1.0 / rate.max(1e-3);
                let mut best = (reads, None);
                for b in [Some(first), f.longest_gap()].into_iter().flatten() {
                    if let Some(c) = f.burst_cost(b).filter(|&c| c < best.0) {
                        best = (c, Some(b));
                    }
                }
                best.1
            }
        };
        if let Some(b) = burst_at {
            let session = f.session;
            f.burst_from = b;
            f.phase = Phase::Burst { sent: now, answered: false };
            let pkt = burst_request((b * BLOCK).min(u32::MAX as u64) as u32).in_session(session);
            self.send(pkt, now, out);
        } else {
            f.read_from = first;
            f.read_mark = (now, f.got);
            f.phase = Phase::Reads(Vec::new());
            self.step_reads(now, out);
        }
    }

    /// Reads under way: those answered (or whose blocks came otherwise) leave the window,
    /// those unanswered for too long are asked again (the window halves), and the window is
    /// filled with the next missing blocks while reads are the quicker way to them. Whether
    /// any are still out.
    fn step_reads(&mut self, now: Instant, out: &mut Vec<Request>) -> bool {
        let f = self.fetch.as_mut().expect("a fetch");
        let Phase::Reads(ws) = &mut f.phase else { return false };
        let mut ws = std::mem::take(ws);
        ws.retain(|w| !f.has(w.pkt.offset as u64 / BLOCK));
        let rto = f.rto();
        // (offset, times asked before)
        let mut ask: Vec<(u32, u32)> = Vec::new();
        ws.retain(|w| {
            let late = now.duration_since(w.sent) >= rto;
            if late {
                ask.push((w.pkt.offset, w.tries + 1));
            }
            !late
        });
        if !ask.is_empty() {
            f.window = (f.window / 2.0).max(2.0);
        }
        while ws.len() + ask.len() < f.window as usize {
            let out_now = |b: u64| ws.iter().any(|w| w.pkt.offset as u64 / BLOCK == b);
            let Some(b) = (f.read_from..f.blocks())
                .find(|&b| !f.has(b) && !out_now(b) && !ask.iter().any(|a| a.0 as u64 / BLOCK == b))
            else {
                break;
            };
            if f.prefer_burst(b) {
                break;
            }
            f.read_from = b + 1;
            ask.push(((b * BLOCK).min(u32::MAX as u64) as u32, 0));
        }
        let session = f.session;
        for (ofs, tries) in ask {
            let mut w = self.send(read_request(ofs).in_session(session), now, out);
            w.tries = tries;
            ws.push(w);
        }
        let f = self.fetch.as_mut().expect("a fetch");
        let busy = !ws.is_empty();
        f.measure_reads(now, !busy);
        f.phase = Phase::Reads(ws);
        busy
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
        self.delete = None;
        sh.delete.clear();
        sh.deleting = false;
    }
}

/// The vehicle's logs over a link: by MAVLink FTP, or by LOG_REQUEST for a board whose
/// LOG_BACKEND_TYPE has Block set and File not (it logs in raw blocks to a flash chip, which
/// FTP can't reach). Which is learned once, before the first listing: from a PARAM_VALUE of
/// LOG_BACKEND_TYPE seen on the link (a ground station fetching parameters), or asked for
/// with PARAM_REQUEST_READ. With no answer, FTP.
#[derive(Default)]
pub struct Downloader {
    ftp: Engine,
    blocks: super::log_request::Engine,
    /// LOG_BACKEND_TYPE, once seen.
    backend: Option<u8>,
    /// PARAM_REQUEST_READ sent: when last, and how often.
    asking: Option<(Instant, u32)>,
    /// FTP was taken because LOG_BACKEND_TYPE went unanswered: a guess, which a later
    /// answer, or the next listing's asking again, replaces.
    guess: Guess,
    /// The board, once an AUTOPILOT_VERSION gave it (and its name, once the banner did).
    board: Option<Board>,
    /// AUTOPILOT_VERSION asked for: when last, and how often.
    asking_board: Option<(Instant, u32)>,
    /// The banner asked for, when: its board name is waited for [`ANSWER_WAIT`] at most.
    asking_banner: Option<Instant>,
    /// The vehicle's type, from the banner's firmware line (`ArduCopter V4.7.3 …`).
    kind: logcore::VehicleType,
    /// The vehicle's type, from HEARTBEAT (when the banner doesn't say).
    heartbeat_kind: logcore::VehicleType,
}

#[derive(Default, PartialEq)]
enum Guess {
    #[default]
    None,
    /// Made: the listing it was made for not yet taken up.
    Made,
    /// Its listing taken up: the next one asks again.
    Listed,
}

/// How a LOG_BACKEND_TYPE reaches the logs: LOG_REQUEST only with Block (4) and not File
/// (1); a board with both keeps files FTP lists.
pub fn via_for(backend: u8) -> Via {
    if backend & 4 != 0 && backend & 1 == 0 {
        Via::LogRequest
    } else {
        Via::Ftp
    }
}

impl Downloader {
    /// Whether a frame from the vehicle answers a request of ours (and isn't telemetry to
    /// keep: a download's data is in its file).
    pub fn claims(&self, id: u32, p: &[u8]) -> bool {
        self.blocks.claims(id, p)
    }

    /// A message from the vehicle: `ftp` is its packet when it is an FTP message to us.
    pub fn on_frame(&mut self, id: u32, p: &[u8], ftp: Option<&Packet>, now: Instant) {
        use super::log_request::{param_value, PARAM_VALUE};
        if let Some(pkt) = ftp {
            self.ftp.on_frame(pkt, now);
        } else if id == 0 {
            // HEARTBEAT: custom_mode (u32), then type
            if let Some(&t) = p.get(4) {
                self.heartbeat_kind = logcore::VehicleType::from_mav_type(t as u32);
            }
        } else if id == AUTOPILOT_VERSION {
            let name = self.board.as_ref().and_then(|b| b.name.clone());
            self.board = Board::from_version(p).map(|b| Board { name, ..b });
            if self.board.is_none() {
                // (an answer without an ID: not asked again)
                self.asking_board = Some((now, u32::MAX));
            }
        } else if id == STATUSTEXT {
            // The flash chip's erase answers in STATUSTEXT too ("Chip erase started").
            self.blocks.on_frame(id, p, now);
            // severity, then text (char[50])
            let text = String::from_utf8_lossy(p.get(1..51).unwrap_or(p.get(1..).unwrap_or_default()));
            let kind = logcore::VehicleType::from_firmware_string(&text);
            if kind != logcore::VehicleType::Unknown {
                self.kind = kind;
            }
            if let Some(b) = self.board.as_mut().filter(|b| b.name.is_none()) {
                b.name = b.name_in(&text);
            }
        } else if id == PARAM_VALUE {
            let (name, value) = param_value(p);
            if name == "LOG_BACKEND_TYPE" {
                self.backend = Some(value as u8);
            }
        } else {
            self.blocks.on_frame(id, p, now);
        }
    }

    /// What to send to `target` now (message ids and payloads), given the shared state.
    pub fn step(&mut self, sh: &mut Downloads, target: (u8, u8), now: Instant) -> Vec<(u32, Vec<u8>)> {
        let mut out = self.ask_board(sh, target, now);
        // The parameters and the logs take turns.
        if self.ftp.params_turn(sh) {
            out.extend(self.ftp.step_params(sh, now).into_iter().map(|r| r.payload(target)));
        } else {
            out.extend(self.step_logs(sh, target, now));
        }
        out
    }

    /// The board into `sh`, once its name came or was waited for, and its requests when
    /// the app wants it: MAV_CMD_REQUEST_MESSAGE of AUTOPILOT_VERSION, three times at
    /// most, then MAV_CMD_DO_SEND_BANNER once.
    fn ask_board(&mut self, sh: &mut Downloads, target: (u8, u8), now: Instant) -> Vec<(u32, Vec<u8>)> {
        let command = |cmd: u16, params: [f32; 7], confirmation: u8| {
            // COMMAND_LONG: param1..7, command, target, confirmation
            let mut p = Vec::with_capacity(33);
            for v in params {
                p.extend(v.to_le_bytes());
            }
            p.extend(cmd.to_le_bytes());
            p.extend([target.0, target.1, confirmation]);
            vec![(76, p)]
        };
        let kind = if self.kind != logcore::VehicleType::Unknown { self.kind } else { self.heartbeat_kind };
        if let Some(b) = &self.board {
            let named = (b.name.is_some() || b.banner_id().is_none()) && self.kind != logcore::VehicleType::Unknown;
            let b = Board { kind, ..b.clone() };
            match self.asking_banner {
                _ if named => sh.board = Some(b),
                Some(at) if now.duration_since(at) >= ANSWER_WAIT => sh.board = Some(b),
                Some(_) => {}
                None if sh.want_board => {
                    self.asking_banner = Some(now);
                    return command(DO_SEND_BANNER, [0.0; 7], 0);
                }
                None => {}
            }
        }
        if !sh.want_board || sh.board_settled() || self.board.is_some() {
            return Vec::new();
        }
        let n = match self.asking_board {
            None => 0,
            Some((at, n)) if n < 3 && now.duration_since(at) >= ANSWER_WAIT => n,
            Some((at, _)) if now.duration_since(at) >= ANSWER_WAIT => {
                sh.board_unknown = true;
                return Vec::new();
            }
            Some(_) => return Vec::new(),
        };
        self.asking_board = Some((now, n + 1));
        // MAV_CMD_REQUEST_MESSAGE
        command(512, [AUTOPILOT_VERSION as f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], n.min(255) as u8)
    }

    /// What the logs' listing, downloads and deletions send now.
    fn step_logs(&mut self, sh: &mut Downloads, target: (u8, u8), now: Instant) -> Vec<(u32, Vec<u8>)> {
        use super::log_request::Msg;
        if self.guess != Guess::None && !sh.working() {
            match self.backend.map(via_for) {
                // It answered since: listed again its way, if that isn't FTP.
                Some(v) => {
                    self.guess = Guess::None;
                    if v != Via::Ftp {
                        sh.via = Some(v);
                        sh.entries = None;
                        sh.dir = None;
                        sh.want_list = true;
                    }
                }
                None if sh.want_list && self.guess == Guess::Listed => {
                    self.guess = Guess::None;
                    sh.via = None;
                }
                None => {}
            }
        }
        if sh.via.is_none() {
            if sh.cancel.take().is_some() {
                (sh.want_list, sh.listing, self.asking) = (false, false, None);
                return Vec::new();
            }
            if !sh.want_list {
                return Vec::new();
            }
            let ask = || vec![Msg::ParamRead("LOG_BACKEND_TYPE").payload(target)];
            match (self.backend, self.asking) {
                (Some(b), _) => sh.via = Some(via_for(b)),
                (None, None) => {
                    self.asking = Some((now, 1));
                    sh.listing = true;
                    return ask();
                }
                (None, Some((at, n))) if now.duration_since(at) >= ANSWER_WAIT => {
                    if n < 3 {
                        self.asking = Some((now, n + 1));
                        return ask();
                    }
                    sh.via = Some(Via::Ftp);
                    self.guess = Guess::Made;
                }
                _ => return Vec::new(),
            }
            self.asking = None;
            sh.listing = false;
        }
        let out = match sh.via {
            Some(Via::LogRequest) => self.blocks.step(sh, now).into_iter().map(|m| m.payload(target)).collect(),
            _ => self.ftp.step(sh, now).into_iter().map(|r| r.payload(target)).collect(),
        };
        if self.guess == Guess::Made && !sh.want_list {
            self.guess = Guess::Listed;
        }
        out
    }

    /// The vehicle's parameters, once they have all come.
    pub fn take_params(&mut self) -> Option<Vec<params::VehicleParam>> {
        self.ftp.got_params.take()
    }

    /// The link is back after it was cut at `cut`.
    pub fn reconnected(&mut self, cut: Instant, now: Instant) {
        self.ftp.reconnected(cut, now);
        self.blocks.reconnected(now);
        if let Some((_, n)) = self.asking {
            self.asking = Some((now - ANSWER_WAIT, n));
        }
        // The board's questions may have been lost in the drop, or their wait run out
        // during it: asked again now, as many times as were left.
        if let Some((_, n)) = self.asking_board.filter(|(_, n)| *n != u32::MAX && self.board.is_none()) {
            self.asking_board = Some((now - ANSWER_WAIT, n.saturating_sub(1)));
        }
        if self.board.as_ref().is_some_and(|b| b.name.is_none()) {
            self.asking_banner = None;
        }
    }

    /// Disk work, with nothing locked: the downloads that ended.
    pub fn disk(&mut self) -> Vec<(usize, Status)> {
        let mut ended = self.ftp.disk();
        ended.extend(self.blocks.disk());
        ended
    }

    /// The link ended.
    pub fn stop(&mut self, sh: &mut Downloads, why: &str) {
        self.ftp.stop(sh, why);
        self.ftp.params = None;
        if sh.params.active() {
            sh.params = ParamsState::Failed(why.to_string());
        }
        self.blocks.stop(sh, why);
        if self.asking.take().is_some() {
            sh.listing = false;
        }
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
    /// Refused while the vehicle was busy with another session's file.
    Busy,
}

impl Listing {
    /// A plain listing failed: kept unless the folder just isn't there.
    fn note_refusal(&mut self, e: u8) {
        if !self.timed && e != err::NOT_FOUND && self.refused.is_none() {
            self.refused = Some((self.dir, e));
        }
    }

    fn on_reply(&mut self, r: &Packet) {
        if self.answer.is_some() {
            return;
        }
        self.answer = Some(match r.error() {
            None => {
                let (logs, n) = parse_listing(&r.data, LOG_DIRS[self.dir]);
                self.seen += n;
                self.got.extend(logs);
                // A page with no entries is the end too (asking again would bring the same).
                if n == 0 {
                    Err(err::EOF)
                } else {
                    Ok(())
                }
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
            Err(e) if busy(e) => Next::Busy,
            // Firmware without times (or one that can't list this folder with them).
            Err(_) if self.timed && self.seen == 0 => {
                self.timed = false;
                Next::Ask(Packet::path(op::LIST, 0, LOG_DIRS[self.dir]))
            }
            // Not this folder: the next, with times again.
            Err(e) if self.seen == 0 && self.dir + 1 < LOG_DIRS.len() => {
                self.note_refusal(e);
                self.dir += 1;
                self.timed = true;
                Next::Ask(Packet::path(op::LIST_TIMED, 0, LOG_DIRS[self.dir]))
            }
            Err(e) if self.seen == 0 => {
                self.note_refusal(e);
                Next::NoFolder
            }
            // Failed part way: what was listed.
            Err(_) => Next::Done,
        }
    }
}

/// Why a request was given up after being refused as busy too often.
const BUSY: &str = "the vehicle is busy with another file transfer (another ground station?)";

/// An FTP error, in words.
fn describe(e: u8) -> &'static str {
    match e {
        err::FAIL => "it failed",
        2 => "a file system error",
        err::INVALID_DATA_SIZE => "a bad request size",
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
        session: SESSION,
        open: false,
        busy: 0,
        size,
        file,
        part,
        blocks_path,
        have,
        got: 0,
        pending: (0, Vec::new()),
        write_err: None,
        phase: Phase::Closed(now),
        last_rx: now,
        last_new: now,
        opening: Some(now),
        gap: None,
        new_by: (0, 0),
        burst_rx: None,
        burst_len: 500,
        burst_from: 0,
        srtt: None,
        rttvar: 0.0,
        window: 2.0,
        read_from: 0,
        read_rate: None,
        read_mark: (now, 0),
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

/// A vehicle's FTP server, as `GCS_FTP.cpp` behaves, behind a link, for tests here and of
/// the link: one worker answering requests in turn from a queue of five (more are
/// dropped), bursts of [`Server::burst_len`] packets that nothing interrupts, paced to a
/// third of the link on a port without flow control, and a link of a given rate, latency
/// and loss.
#[cfg(test)]
pub(crate) mod sim {
    use super::*;
    use std::collections::VecDeque;

    /// Requests the firmware holds waiting (`AP_MAVLINK_FTP_MAX_SESSIONS`, 5 in 4.6 too).
    const QUEUE: usize = 5;

    pub struct Server {
        /// The log folder, and its files (name, bytes, time).
        pub dir: String,
        pub files: Vec<(String, Vec<u8>, u32)>,
        /// Firmware without ListDirectoryWithTime.
        pub no_times: bool,
        /// A listing's end answered with an empty page rather than a Nack.
        pub empty_end: bool,
        /// Packets a burst sends at most: 2000 now, 500 in 4.6 and before.
        pub burst_len: u32,
        /// The file open, the session it is open in, and when FTP last answered anything
        /// (ms): one file at a time, as in firmware before sessions (4.6 and older), the
        /// stricter case.
        pub open: Option<(usize, u8, f64)>,
        /// A burst under way: file, offset, packets left, its seq, its session.
        burst: Option<(usize, u64, u32, u16, u8)>,
        /// Requests arrived and waiting, and the last reply, for repeats.
        requests: VecDeque<Packet>,
        last: Option<(u16, Packet)>,
        /// The link: packets a second it carries from the vehicle, latency each way (ms),
        /// how long a tick is (ms), and whether bursts are paced (a serial port without flow
        /// control: a third of the link).
        pub rate: f64,
        pub latency_ms: f64,
        pub tick_ms: f64,
        pub paced: bool,
        /// Packets lost, each way: at random (this share), every n-th reply, and every
        /// reply for a stretch of ticks (the link out).
        pub loss: f64,
        pub lose_every: u64,
        pub lose_burst: std::ops::Range<u64>,
        /// A burst's last block of the file says the burst is complete, without the EOF
        /// error after it (not ArduPilot: a server that might).
        pub complete_at_end: bool,
        seed: u64,
        /// Replies sent (lost or not), and their bytes of file data.
        pub sent: u64,
        ticks: u64,
        now: f64,
        /// When the worker can go on (its sends wait for room on the port; a burst sleeps).
        free_at: f64,
        /// When the link has sent what it holds.
        line_free: f64,
        inbound: VecDeque<(f64, Packet)>,
        outbound: VecDeque<(f64, Packet)>,
    }

    impl Server {
        pub fn new(dir: &str, files: Vec<(String, Vec<u8>, u32)>) -> Self {
            Server {
                dir: dir.into(),
                files,
                no_times: false,
                empty_end: false,
                burst_len: 2000,
                open: None,
                burst: None,
                requests: VecDeque::new(),
                last: None,
                rate: 4000.0,
                latency_ms: 0.0,
                tick_ms: 10.0,
                paced: false,
                loss: 0.0,
                lose_every: u64::MAX,
                lose_burst: 0..0,
                complete_at_end: false,
                seed: 0x9e37_79b9_7f4a_7c15,
                sent: 0,
                ticks: 0,
                now: 0.0,
                free_at: 0.0,
                line_free: 0.0,
                inbound: VecDeque::new(),
                outbound: VecDeque::new(),
            }
        }

        /// Anything on its way or to do.
        pub fn busy(&self) -> bool {
            self.burst.is_some() || !self.requests.is_empty() || !self.inbound.is_empty() || !self.outbound.is_empty()
        }

        /// The time on its clock, in seconds.
        pub fn secs(&self) -> f64 {
            self.now / 1000.0
        }

        fn random(&mut self) -> f64 {
            self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.seed >> 11) as f64 / (1u64 << 53) as f64
        }

        fn file(&self, path: &str) -> Option<usize> {
            let name = path.strip_prefix(&self.dir)?.trim_start_matches('/');
            self.files.iter().position(|(n, _, _)| n == name)
        }

        /// A request sent to the vehicle: it arrives after the latency, if not lost.
        pub fn handle(&mut self, q: &Packet) {
            if self.loss > 0.0 && self.random() < self.loss {
                return;
            }
            self.inbound.push_back((self.now + self.latency_ms, q.clone()));
        }

        /// File `i` held open by another program, in use now.
        pub fn hold(&mut self, i: usize) {
            self.open = Some((i, 99, self.now));
        }

        /// The open file closed and its burst ended, as when the vehicle ends an idle
        /// session (the link out for a while).
        pub fn end_session(&mut self) {
            self.open = None;
            self.burst = None;
        }

        fn airtime(&self) -> f64 {
            1000.0 / self.rate
        }

        /// A reply sent at `t`: on the link once it has room, arriving after the latency.
        /// The worker waits while the port's buffer (two packets) is full.
        fn emit(&mut self, r: Packet, t: f64) -> f64 {
            self.sent += 1;
            let lost = self.sent.is_multiple_of(self.lose_every)
                || self.lose_burst.contains(&self.ticks)
                || (self.loss > 0.0 && self.random() < self.loss);
            let depart = t.max(self.line_free);
            self.line_free = depart + self.airtime();
            if !lost {
                self.outbound.push_back((self.line_free + self.latency_ms, r));
            }
            t.max(self.line_free - 2.0 * self.airtime())
        }

        /// Requests arrived by `t` join the queue, or are dropped when it is full.
        fn admit(&mut self, t: f64) {
            while self.inbound.front().is_some_and(|(at, _)| *at <= t) {
                let (_, q) = self.inbound.pop_front().expect("one");
                if self.requests.len() < QUEUE {
                    self.requests.push_back(q);
                }
            }
        }

        /// One tick: the worker's work in it, and the replies that arrive in it.
        pub fn tick(&mut self) -> Vec<Packet> {
            self.ticks += 1;
            let end = self.now + self.tick_ms;
            loop {
                let t = self.free_at.max(self.now);
                if t >= end {
                    break;
                }
                self.admit(t);
                if let Some((i, ofs, left, seq, session)) = self.burst {
                    let b = &self.files[i].1;
                    let at = (ofs as usize).min(b.len());
                    let n = (b.len() - at).min(BLOCK as usize);
                    let mut r = Packet {
                        seq,
                        session,
                        opcode: op::ACK,
                        req_opcode: op::BURST,
                        offset: ofs as u32,
                        ..Default::default()
                    };
                    if n == 0 {
                        r.opcode = op::NAK;
                        r.data = vec![err::EOF];
                        r.burst_complete = true;
                        self.burst = None;
                    } else {
                        r.data = b[at..at + n].to_vec();
                        let last = at + n == b.len() && self.complete_at_end;
                        r.burst_complete = left == 1 || last;
                        self.burst =
                            (left > 1 && !last).then_some((i, ofs + n as u64, left - 1, seq.wrapping_add(1), session));
                    }
                    let free = self.emit(r, t);
                    self.free_at = free + if self.paced { 3.0 * self.airtime() } else { 0.0 };
                    if let Some(o) = &mut self.open {
                        o.2 = t;
                    }
                } else if let Some(q) = self.requests.pop_front() {
                    self.free_at = match self.answer(&q, t) {
                        Some(r) => self.emit(r, t),
                        None => t,
                    };
                } else {
                    // Idle until the next request arrives.
                    match self.inbound.front() {
                        Some((at, _)) if *at < end => self.free_at = *at,
                        _ => {
                            self.free_at = end;
                            break;
                        }
                    }
                }
            }
            self.admit(end);
            self.now = end;
            let mut out = Vec::new();
            while self.outbound.front().is_some_and(|(at, _)| *at <= end) {
                out.push(self.outbound.pop_front().expect("one").1);
            }
            out
        }

        /// The worker's answer to a request at time `t` (None when a burst starts).
        fn answer(&mut self, q: &Packet, t: f64) -> Option<Packet> {
            let mut r =
                Packet { seq: q.seq.wrapping_add(1), session: q.session, req_opcode: q.opcode, ..Default::default() };
            // A repeat: the reply it had.
            if let Some((seq, last)) = &self.last {
                if *seq == q.seq && q.opcode != op::BURST {
                    return Some(last.clone());
                }
            }
            let path = String::from_utf8_lossy(&q.data).trim_end_matches('\0').to_string();
            let nak = |r: &mut Packet, e: u8| {
                r.opcode = op::NAK;
                r.data = vec![e];
            };
            r.opcode = op::ACK;
            // A file left open by a session is closed for another once FTP has answered
            // nothing for 3 s; until then the other's requests are refused (and answering
            // them counts).
            if let Some((_, s, used)) = self.open {
                if s != q.session && t - used >= 3000.0 {
                    self.open = None;
                }
            }
            let mine = self.open.is_some_and(|(_, s, _)| s == q.session);
            if let Some(o) = &mut self.open {
                o.2 = t;
            }
            match q.opcode {
                // Another session's end or reset is only acknowledged.
                op::RESET | op::TERMINATE => {
                    if mine {
                        self.open = None;
                        self.burst = None;
                    }
                }
                _ if self.open.is_some() && !mine => nak(&mut r, err::INVALID_SESSION),
                // A path's size is its length (4.5 and 4.6 refuse one counting the zero).
                op::LIST | op::LIST_TIMED | op::OPEN_RO | op::REMOVE if q.data.is_empty() || q.data.contains(&0) => {
                    nak(&mut r, err::INVALID_DATA_SIZE)
                }
                // Older firmware fails a request it doesn't know (master says unknown).
                op::LIST_TIMED if self.no_times => nak(&mut r, err::FAIL),
                op::LIST | op::LIST_TIMED => {
                    if path.trim_end_matches('/') != self.dir {
                        nak(&mut r, err::NOT_FOUND);
                    } else {
                        let timed = q.opcode == op::LIST_TIMED;
                        let mut entries: Vec<String> = vec!["D.".into(), "D..".into()];
                        entries.push(if timed { "FLASTLOG.TXT\t3\t0".into() } else { "FLASTLOG.TXT\t3".into() });
                        for (n, b, t) in &self.files {
                            entries.push(if timed {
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
                        if d.is_empty() && !self.empty_end {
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
                        self.open = Some((i, q.session, t));
                        r.data = (self.files[i].1.len() as u32).to_le_bytes().to_vec();
                    }
                },
                op::READ => match self.open {
                    None => nak(&mut r, err::NOT_FOUND),
                    Some((i, _, _)) => {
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
                    Some((i, _, _)) => {
                        self.burst = Some((i, q.offset as u64, self.burst_len, q.seq.wrapping_add(1), q.session));
                        return None;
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
            Some(r)
        }
    }
}

#[cfg(test)]
mod tests {
    /// Who the vehicle is: AUTOPILOT_VERSION asked for three times at most, and only when
    /// the app wants it; then the banner, whose board line names the folder.
    #[test]
    fn the_board_is_asked_for_and_named() {
        let mut p = vec![0u8; 78];
        p[8..16].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        p[16..20].copy_from_slice(&0x0407_03FFu32.to_le_bytes());
        p[28..32].copy_from_slice(&(140u32 << 16).to_le_bytes());
        let b = Board::from_version(&p).unwrap();
        assert_eq!((b.uid.clone(), b.firmware(), b.apj), (vec![1, 2, 3, 4, 5, 6, 7, 8], "4.7.3".to_string(), 140));
        assert_eq!(b.folder(), format!("board140-4.7.3-{}", b.hash()));
        assert_eq!(b.hash().len(), 8);
        p[60..72].copy_from_slice(&[0x10, 0, 0x20, 0, 1, 2, 3, 4, 5, 6, 7, 0]);
        p[16..20].copy_from_slice(&0x0408_0080u32.to_le_bytes());
        let b = Board::from_version(&p).unwrap();
        assert_eq!(b.uid.len(), 12, "uid2 first, whole though it ends in a zero");
        assert_eq!(b.firmware(), "4.8.0-beta");
        assert_eq!(
            b.name_in("CubeOrangePlus-bdshot 00200010 04030201 00070605\0\0"),
            Some("CubeOrangePlus-bdshot".into())
        );
        assert_eq!(b.name_in("ArduCopter V4.8.0-beta (abc1234)"), None);
        assert_eq!(b.name_in("CubeOrange 11111111 04030201 00070605"), None, "another board's");
        assert_eq!(Board::from_version(&[0; 40]), None, "truncated, no ID");

        let mut dl = Downloader::default();
        let mut sh = Downloads::default();
        let t0 = Instant::now();
        let sent = |dl: &mut Downloader, sh: &mut Downloads, t: Duration| {
            dl.step(sh, (1, 1), t0 + t)
                .into_iter()
                .filter(|(id, _)| *id == 76)
                .map(|(_, p)| u16::from_le_bytes([p[28], p[29]]))
                .collect::<Vec<_>>()
        };
        assert_eq!(sent(&mut dl, &mut sh, Duration::ZERO), [0u16; 0], "not unless wanted");
        sh.want_board = true;
        assert_eq!(sent(&mut dl, &mut sh, Duration::ZERO), [512]);
        assert_eq!(sent(&mut dl, &mut sh, Duration::from_millis(100)), [0u16; 0], "waits for an answer");
        assert_eq!(sent(&mut dl, &mut sh, ANSWER_WAIT), [512]);
        dl.on_frame(AUTOPILOT_VERSION, &p, None, t0);
        assert_eq!(sent(&mut dl, &mut sh, ANSWER_WAIT), [DO_SEND_BANNER], "then the banner");
        assert!(!sh.board_settled(), "waiting for the board's name");
        let banner = |line: &str| {
            let mut text = vec![6u8];
            text.extend(line.as_bytes());
            text
        };
        dl.on_frame(STATUSTEXT, &banner("ArduCopter V4.8.0-beta (abc1234)"), None, t0);
        dl.on_frame(STATUSTEXT, &banner("CubeOrangePlus-bdshot 00200010 04030201 00070605"), None, t0);
        assert_eq!(sent(&mut dl, &mut sh, ANSWER_WAIT), [0u16; 0]);
        let folder = format!("CubeOrangePlus-bdshot-4.8.0-beta-{}", b.hash());
        assert_eq!(sh.vehicle_dir(Path::new("d")), Path::new("d").join("Copter").join(&folder));

        // No banner: the board's type number names it, and HEARTBEAT its type (a rover),
        // once waited for.
        let (mut dl, mut sh) = (Downloader::default(), Downloads { want_board: true, ..Default::default() });
        dl.on_frame(0, &[0, 0, 0, 0, 10, 3, 0, 0, 3], None, t0);
        sent(&mut dl, &mut sh, Duration::ZERO);
        dl.on_frame(AUTOPILOT_VERSION, &p, None, t0);
        assert_eq!(sent(&mut dl, &mut sh, Duration::ZERO), [DO_SEND_BANNER]);
        sent(&mut dl, &mut sh, ANSWER_WAIT);
        assert_eq!(
            sh.board.as_ref().map(Board::path),
            Some(Path::new("Rover").join(format!("board140-4.8.0-beta-{}", b.hash())))
        );

        // No answer: unknown after three tries.
        let (mut dl, mut sh) = (Downloader::default(), Downloads { want_board: true, ..Default::default() });
        for k in 0..3 {
            assert_eq!(sent(&mut dl, &mut sh, ANSWER_WAIT * k), [512]);
        }
        assert_eq!(sent(&mut dl, &mut sh, ANSWER_WAIT * 3), [0u16; 0]);
        assert!(sh.board_unknown && sh.board_settled());
    }

    /// A vehicle's logs from every firmware it had: the folders ending in its ID's hash.
    #[test]
    fn a_vehicles_folders_are_found_by_its_hash() {
        let dir = std::env::temp_dir().join(format!("strake-vehicle-dirs-{}", std::process::id()));
        let b = Board {
            uid: vec![9; 12],
            version: 0x0407_03FF,
            apj: 140,
            name: Some("CubeOrange".into()),
            kind: logcore::VehicleType::Copter,
        };
        // (in its type's folder, or in the download folder itself, from before)
        for d in [
            format!("CubeOrange-4.6.2-{}", b.hash()),
            format!("Copter/{}", b.folder()),
            "Copter/CubeOrange-4.7.3-00000000".into(),
        ] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let sh = Downloads { board: Some(b.clone()), ..Default::default() };
        let mut found: Vec<String> =
            sh.vehicle_dirs(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        found.sort();
        assert_eq!(found, [format!("CubeOrange-4.6.2-{}", b.hash()), b.folder()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Which logs Download new logs on connecting takes: those the folder lacks (by name
    /// and size), not the one still being written, and with newer only, the newer ones.
    #[test]
    fn new_logs_are_those_the_folder_lacks() {
        let e = |id: u16, time_utc: u32, size: u32| LogEntry { id, time_utc, size, path: String::new() };
        let day = 1_766_000_000;
        let logs = vec![e(1, day, 100), e(2, day + 3600, 200), e(3, day + 7200, 300), e(4, 0, 400)];
        let named = |l: &LogEntry, suffix: &str| file_name(l).replace(".bin", &format!("{suffix}.bin"));
        let present = vec![
            (named(&logs[0], ""), 100),
            // log 2 twice over, the second copy complete
            (named(&logs[1], ""), 150),
            (named(&logs[1], " (2)"), 200),
            // a renamed or other file
            ("flight.bin".to_string(), 300),
        ];
        let ids = |v: Vec<LogEntry>| v.iter().map(|l| l.id).collect::<Vec<_>>();
        let (new, writing) = missing(&logs, &logs, &present, None);
        assert_eq!((ids(new), writing), (vec![4, 3], None));
        // Newer only: newer than the newest in the vehicle's folder (log 1 there: logs 2
        // and 3, 2 being short); log 4 has no time, so it can't be placed.
        let (new, _) = missing(&logs, &logs, &present[..2], Some(&present[..1]));
        assert_eq!(ids(new), [4, 3, 2]);
        // Log 2 the newest there: only log 3 (and 4) after it.
        let (new, _) = missing(&logs, &logs, &present[..1], Some(&present[1..3]));
        assert_eq!(ids(new), [4, 3]);
        // Nothing in the vehicle's folder yet: every log it lacks.
        let (new, _) = missing(&logs, &logs, &present, Some(&[]));
        assert_eq!(ids(new), [4, 3]);
        // The newest changed between the listings: left out, and said.
        let mut grown = logs.clone();
        grown[3].size = 500;
        let (new, writing) = missing(&logs, &grown, &present, None);
        assert_eq!((ids(new), writing.map(|w| w.id)), (vec![3], Some(4)));
    }

    /// Files named in another time zone are still the logs they are, and still tell which is
    /// the newest there.
    #[test]
    fn logs_named_in_another_time_zone_are_there() {
        let e = |id: u16, time_utc: u32, size: u32| LogEntry { id, time_utc, size, path: String::new() };
        let day = 1_766_000_000;
        let logs = vec![e(1, day, 100), e(2, day + 3600, 200), e(3, day + 7200, 300)];
        // The name log `l` got where local time was `secs` ahead of here.
        let named = |l: &LogEntry, secs: i64| file_name(&e(l.id, (l.time_utc as i64 + secs) as u32, l.size));
        let ids = |v: Vec<LogEntry>| v.iter().map(|l| l.id).collect::<Vec<_>>();
        for secs in [9 * 3600, -7 * 3600, 5 * 3600 + 45 * 60] {
            let there = vec![(named(&logs[0], secs), 100), (named(&logs[1], secs).replace(".bin", " (2).bin"), 200)];
            assert_eq!(ids(missing(&logs, &logs, &there, None).0), [3], "{secs}");
            // Newer only: log 3 is, though the files' names can be later than its own.
            assert_eq!(ids(missing(&logs, &logs, &there, Some(&there)).0), [3], "{secs}");
        }
        // Not a time zone apart, too far apart, or another size: other logs.
        for (secs, size) in [(60, 100), (27 * 3600, 100), (3600, 101)] {
            let there = vec![(named(&logs[0], secs), size)];
            assert_eq!(ids(missing(&logs, &logs, &there, None).0), [3, 2, 1], "{secs} {size}");
        }
    }

    use super::sim::Server;
    use super::*;

    /// LOG_BACKEND_TYPE unanswered: FTP is a guess. The next listing asks again, and an
    /// answer that comes later lists the logs its way.
    #[test]
    fn an_unanswered_backend_is_asked_again_or_taken_when_it_comes() {
        use super::super::log_request::{LOG_ENTRY, PARAM_VALUE};
        let asks = |out: &[(u32, Vec<u8>)]| out.iter().filter(|(id, _)| *id == 20).count();
        let unanswered = |d: &mut Downloader, sh: &mut Downloads, now: &mut Instant| {
            sh.want_list = true;
            let mut n = 0;
            while sh.via.is_none() {
                n += asks(&d.step(sh, (1, 1), *now));
                *now += Duration::from_millis(100);
            }
            assert_eq!((n, sh.via), (3, Some(Via::Ftp)), "three tries, then FTP");
            // The FTP listing, stopped (no FTP answers either).
            sh.cancel = Some(false);
            d.step(sh, (1, 1), *now);
            assert!(!sh.busy());
        };
        let mut now = Instant::now();
        let (mut d, mut sh) = (Downloader::default(), Downloads::default());
        unanswered(&mut d, &mut sh, &mut now);
        // Refresh list: asked again.
        sh.want_list = true;
        assert_eq!(asks(&d.step(&mut sh, (1, 1), now)), 1);
        assert_eq!(sh.via, None);
        // Unanswered again; then a PARAM_VALUE of it comes (a ground station fetching
        // parameters): a flash chip's logs, listed by LOG_REQUEST_LIST.
        sh.cancel = Some(false);
        d.step(&mut sh, (1, 1), now);
        unanswered(&mut d, &mut sh, &mut now);
        let mut pv = 4f32.to_le_bytes().to_vec();
        pv.extend([0; 4]);
        let mut name = *b"LOG_BACKEND_TYPE";
        pv.extend(name.iter_mut().map(|b| *b));
        pv.push(2);
        d.on_frame(PARAM_VALUE, &pv, None, now);
        let out = d.step(&mut sh, (1, 1), now);
        assert_eq!(sh.via, Some(Via::LogRequest));
        assert!(out.iter().any(|(id, _)| *id == LOG_ENTRY - 1), "LOG_REQUEST_LIST: {out:?}");
    }

    /// The board's questions, cut off by a drop, are asked again once the link is back.
    #[test]
    fn the_board_is_asked_again_after_a_drop() {
        let t0 = Instant::now();
        let (mut d, mut sh) = (Downloader::default(), Downloads { want_board: true, ..Default::default() });
        let asks = |out: Vec<(u32, Vec<u8>)>| out.iter().filter(|(id, _)| *id == 76).count();
        assert_eq!(asks(d.step(&mut sh, (1, 1), t0)), 1);
        // Lost in a drop: the link back 100 ms later asks again at once, not after its wait.
        let back = t0 + Duration::from_millis(100);
        d.reconnected(t0, back);
        assert_eq!(asks(d.step(&mut sh, (1, 1), back)), 1);
        // Its answer comes; the banner is asked for, and lost in another drop.
        let mut p = vec![0u8; 78];
        p[60..72].copy_from_slice(&[0x10, 0, 0x20, 0, 1, 2, 3, 4, 5, 6, 7, 0]);
        d.on_frame(AUTOPILOT_VERSION, &p, None, back);
        assert_eq!(asks(d.step(&mut sh, (1, 1), back)), 1, "the banner");
        let later = back + ANSWER_WAIT * 2;
        d.reconnected(back, later);
        assert_eq!(asks(d.step(&mut sh, (1, 1), later)), 1, "the banner again");
        assert!(!sh.board_settled(), "its name waited for again");
    }

    /// A flash chip's erase: the vehicle's STATUSTEXT reaches the LOG_REQUEST engine through
    /// the board's name reading, so LOG_ERASE goes once and the list follows.
    #[test]
    fn a_flash_chip_erase_hears_its_answer() {
        use crate::live::log_request::{LOG_ENTRY, PARAM_VALUE};
        let mut now = Instant::now();
        let (mut d, mut sh) = (Downloader::default(), Downloads::default());
        let mut pv = 4f32.to_le_bytes().to_vec();
        pv.extend([0; 4]);
        pv.extend(*b"LOG_BACKEND_TYPE");
        pv.push(2);
        d.on_frame(PARAM_VALUE, &pv, None, now);
        sh.via = Some(Via::LogRequest);
        sh.erase = true;
        let erases = |out: &[(u32, Vec<u8>)]| out.iter().filter(|(id, _)| *id == 121).count();
        let mut n = erases(&d.step(&mut sh, (1, 1), now));
        assert_eq!(n, 1, "LOG_ERASE");
        let mut st = vec![6u8];
        st.extend(*b"Chip erase complete");
        d.on_frame(STATUSTEXT, &st, None, now);
        let mut listed = false;
        for _ in 0..100 {
            now += Duration::from_millis(100);
            let out = d.step(&mut sh, (1, 1), now);
            n += erases(&out);
            listed |= out.iter().any(|(id, _)| *id == LOG_ENTRY - 1);
        }
        assert_eq!(n, 1, "not sent again");
        assert!(listed && !sh.deleting, "listed again: {:?}", sh.list_note);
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
            let ended = e.disk();
            sh.ended(ended);
            for p in v.tick() {
                e.on_frame(&p, now);
            }
            let resetting = matches!(e.reset, Reset::Asked(_));
            if !sh.busy() && !resetting && e.list.is_none() && e.fetch.is_none() && e.delete.is_none() && !v.busy() {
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

    /// A log shorter than a burst ends its bursts at its end: bursts' length, carried to
    /// the next download, isn't taken from them.
    #[test]
    fn a_short_log_leaves_the_burst_length() {
        // As ArduPilot ends a burst at the end of the file (an EOF error), and without one.
        for complete_at_end in [false, true] {
            let d = dir(&format!("short-{complete_at_end}"));
            let mut v = server("/APM/LOGS", &[239 * 20 + 3]);
            v.complete_at_end = complete_at_end;
            let (mut e, mut sh) = listed(&mut v);
            let entry = sh.entries.clone().unwrap()[0].clone();
            sh.jobs.push(Job::new(entry, d.join("x.bin")));
            run(&mut e, &mut sh, &mut v, 30.0);
            assert!(matches!(&sh.jobs[0].status, Status::Done(p) if std::fs::read(p).unwrap() == v.files[0].1));
            assert_eq!(e.pace.map(|p| p.burst_len), Some(500), "kept ({complete_at_end})");
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// The block map's scans, a word at a time, agree with going block by block.
    #[test]
    fn the_block_map_is_scanned_by_words() {
        let d = dir("blocks");
        let entry = LogEntry { id: 1, time_utc: 0, size: 239 * 1000 + 5, path: "/APM/LOGS/1.BIN".into() };
        let mut f = start(&Job::new(entry, d.join("x.bin")), 0, Instant::now()).unwrap();
        let n = f.blocks();
        let naive_gap = |f: &Fetch| {
            let first = (0..n).find(|&b| !f.has(b))?;
            let run = (first..n).take_while(|&b| !f.has(b)).count() as u64;
            Some((first, run, first + run == n))
        };
        let naive_longest = |f: &Fetch| {
            let mut best: Option<(u64, u64)> = None;
            let mut b = 0;
            while b < n {
                if f.has(b) {
                    b += 1;
                    continue;
                }
                let e = (b..n).find(|&k| f.has(k)).unwrap_or(n);
                if best.is_none_or(|(_, l)| e - b > l) {
                    best = Some((b, e - b));
                }
                b = e;
            }
            best.map(|x| x.0)
        };
        let mut seed = 12345u64;
        for round in 0..40 {
            assert_eq!(f.count(), (0..n).filter(|&b| f.has(b)).count() as u64, "round {round}");
            assert_eq!(f.first_gap(), naive_gap(&f), "round {round}");
            assert_eq!(f.longest_gap(), naive_longest(&f), "round {round}");
            for _ in 0..(round * 7 + 1) {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let b = (seed >> 33) % n;
                // Runs, some across word boundaries.
                for k in b..(b + seed % 90).min(n) {
                    f.mark(k);
                }
            }
        }
        (0..n).for_each(|b| {
            f.mark(b);
        });
        assert_eq!((f.count(), f.first_gap(), f.longest_gap()), (n, None, None));
        let _ = std::fs::remove_dir_all(&d);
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

    /// A log that has grown since it was listed: the progress is of its size now.
    #[test]
    fn progress_is_of_the_size_now() {
        let d = dir("grown");
        let mut v = server("/APM/LOGS", &[239 * 100]);
        v.rate = 1000.0;
        let (_, mut sh) = listed(&mut v);
        let entry = sh.entries.clone().unwrap()[0].clone();
        v.files[0].1.resize(239 * 5000, 7);
        sh.jobs.push(Job::new(entry, d.join("x.bin")));
        run(&mut Engine::default(), &mut sh, &mut v, 2.5);
        let Status::Running { done, size, .. } = sh.jobs[0].status else { panic!("{:?}", sh.jobs[0].status) };
        assert_eq!(size, 239 * 5000);
        assert!(done > 239 * 100 && done < size, "{done}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A log that grows while it downloads (the vehicle still writes it): its short last
    /// block, had already, is filled up, whether the growth shows as bytes past the end or
    /// as a larger size when the file is opened again. What is saved is the log as far as it
    /// goes: at least to the size it had when opened.
    #[test]
    fn a_log_that_grows_meanwhile_is_exact() {
        for cut in [false, true] {
            let d = dir(&format!("growing-{cut}"));
            let mut v = server("/APM/LOGS", &[239 * 12_000 + 100]);
            let (mut e, mut sh) = listed(&mut v);
            let entry = sh.entries.clone().unwrap()[0].clone();
            sh.jobs.push(Job::new(entry, d.join("x.bin")));
            run(&mut e, &mut sh, &mut v, 1.5);
            let f = e.fetch.as_ref().expect("under way");
            assert!(f.has(12_000) && !f.has(11_000), "the end had, the middle not");
            let opened = v.files[0].1.len();
            v.files[0].1.extend(log_bytes(239 * 50 + 30, 99));
            if cut {
                v.end_session();
                e.reconnected(Instant::now(), Instant::now());
            }
            run(&mut e, &mut sh, &mut v, 60.0);
            let Status::Done(p) = &sh.jobs[0].status else { panic!("{:?}", sh.jobs[0].status) };
            let (got, want) = (std::fs::read(p).unwrap(), &v.files[0].1);
            let least = if cut { want.len() } else { opened };
            assert!((least..=want.len()).contains(&got.len()), "{} of {}, cut: {cut}", got.len(), want.len());
            assert_eq!(got.iter().zip(want).position(|(a, b)| a != b), None, "first wrong byte, cut: {cut}");
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    /// Stopped part way, the download goes on from what it has: the blocks already there
    /// aren't asked for again. Stop and discard leaves nothing.
    #[test]
    fn a_stopped_download_goes_on_from_where_it_was() {
        let d = dir("resume");
        let mut v = server("/APM/LOGS", &[239 * 5000 + 17]);
        v.rate = 1000.0;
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
        e.disk();
        assert_eq!(sh.jobs[0].status, Status::Stopped { kept: true });
        assert!(part_paths(&path).0.exists() && part_paths(&path).1.exists());
        // Again, with a new engine (as after reconnecting): from what was saved.
        sh.jobs[0].status = Status::Queued;
        let mut e = Engine::default();
        // Sessions reset first (answered before anything else is asked).
        for r in e.step(&mut sh, Instant::now()) {
            v.handle(&r.0);
        }
        // (behind what the vehicle was still sending of the stopped download)
        for _ in 0..10_000 {
            if matches!(e.reset, Reset::Done) {
                break;
            }
            for p in v.tick() {
                e.on_frame(&p, Instant::now());
            }
        }
        assert!(matches!(e.reset, Reset::Done), "reset answered");
        e.step(&mut sh, Instant::now());
        e.step(&mut sh, Instant::now());
        let done = match sh.jobs[0].status {
            Status::Running { done, .. } => done,
            ref s => panic!("{s:?}"),
        };
        assert!(done >= 2000 * BLOCK, "went on rather than starting over: {done}");
        run(&mut e, &mut sh, &mut v, 120.0);
        assert!(matches!(&sh.jobs[0].status, Status::Done(p) if std::fs::read(p).unwrap() == v.files[0].1));
        // Stopped and discarded: nothing left beside it; one stopped before keeps its files.
        let stop = |e: &mut Engine, sh: &mut Downloads, v: &mut Server, discard: bool| {
            sh.cancel = Some(discard);
            for r in e.step(sh, Instant::now()) {
                v.handle(&r.0);
            }
            e.disk();
        };
        let kept = d.join("z.bin");
        sh.jobs.push(Job::new(entry.clone(), kept.clone()));
        run(&mut e, &mut sh, &mut v, 1.0);
        stop(&mut e, &mut sh, &mut v, false);
        let other = d.join("y.bin");
        sh.jobs.push(Job::new(entry, other.clone()));
        run(&mut e, &mut sh, &mut v, 1.0);
        assert!(part_paths(&other).0.exists());
        stop(&mut e, &mut sh, &mut v, true);
        assert!(!part_paths(&other).0.exists() && !part_paths(&other).1.exists());
        assert!(part_paths(&kept).0.exists() && part_paths(&kept).1.exists(), "stopped before: kept");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Only the download's own session, with its file open, brings its bytes: a burst of an
    /// earlier download still on its way, or an answer before the file is open, is not.
    #[test]
    fn bytes_of_another_session_are_not_the_logs() {
        let d = dir("sessions");
        let mut v = server("/APM/LOGS", &[239 * 3000, 239 * 2000 + 5]);
        v.rate = 1000.0;
        let (mut e, mut sh) = listed(&mut v);
        let entries = sh.entries.clone().unwrap();
        sh.jobs.push(Job::new(entries[0].clone(), d.join("a.bin")));
        run(&mut e, &mut sh, &mut v, 1.0);
        let old = e.fetch.as_ref().unwrap().session;
        sh.cancel = Some(false);
        for r in e.step(&mut sh, Instant::now()) {
            v.handle(&r.0);
        }
        e.disk();
        let junk = |session: u8, offset: u32| Packet {
            session,
            opcode: op::ACK,
            req_opcode: op::BURST,
            offset,
            data: vec![0xee; BLOCK as usize],
            ..Default::default()
        };
        sh.jobs.push(Job::new(entries[1].clone(), d.join("b.bin")));
        let now = Instant::now();
        for r in e.step(&mut sh, now) {
            v.handle(&r.0);
        }
        let new = e.fetch.as_ref().unwrap().session;
        assert_ne!(new, old);
        // Before the file is open, even in its session; after, in the old session.
        e.on_frame(&junk(new, 0), now);
        run(&mut e, &mut sh, &mut v, 0.2);
        for k in 0..2000 {
            e.on_frame(&junk(old, k * BLOCK as u32), now);
        }
        run(&mut e, &mut sh, &mut v, 120.0);
        assert!(matches!(&sh.jobs[1].status, Status::Done(p) if std::fs::read(p).unwrap() == v.files[1].1));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The vehicle busy (a file left open by another program) refuses to open the log: it
    /// is asked again once the other is idle. A session the vehicle ends part way (the link
    /// out a while) is opened again, and the download goes on.
    #[test]
    fn a_busy_vehicle_and_an_ended_session_are_waited_out() {
        let d = dir("busy");
        let mut v = server("/APM/LOGS", &[239 * 4000 + 1]);
        v.rate = 1000.0;
        let (mut e, mut sh) = listed(&mut v);
        let entry = sh.entries.clone().unwrap()[0].clone();
        v.hold(0);
        sh.jobs.push(Job::new(entry, d.join("x.bin")));
        run(&mut e, &mut sh, &mut v, 2.0);
        assert!(e.fetch.as_ref().is_some_and(|f| !f.open && f.busy > 0), "refused while the other uses it");
        // (Each run's clock starts from now: this one passes the 3.5 s wait from the first's
        // start.)
        run(&mut e, &mut sh, &mut v, 5.0);
        assert!(e.fetch.as_ref().is_some_and(|f| f.open), "opened once the other was idle");
        v.end_session();
        run(&mut e, &mut sh, &mut v, 120.0);
        assert!(matches!(&sh.jobs[0].status, Status::Done(p) if std::fs::read(p).unwrap() == v.files[0].1));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Firmware before 4.7, holding a file another program (or Strake before it reconnected)
    /// left open: listing and deleting are refused until FTP has been quiet for 3 s, so
    /// they wait rather than ask at once (which would keep it busy), then go on. Its plain
    /// listing (no times) and its sizes (a path's length without the zero) are taken.
    #[test]
    fn older_firmware_busy_with_a_file_left_open() {
        let mut v = server("/APM/LOGS", &[1000, 2000, 3000]);
        v.no_times = true;
        v.hold(1);
        let (mut e, mut sh) = listed(&mut v);
        let entries = sh.entries.clone().unwrap_or_else(|| panic!("{:?}", sh.list_note));
        assert_eq!(entries.len(), 3);
        v.hold(1);
        sh.delete.push(entries[0].id);
        run(&mut e, &mut sh, &mut v, 30.0);
        assert!(sh.list_note.is_none(), "{:?}", sh.list_note);
        assert_eq!(v.files.len(), 2, "deleted on the vehicle");
    }

    /// Armed while the file is being opened (its answer lost): opened once disarmed, never
    /// read unopened. A listing that ends with an empty page ends.
    #[test]
    fn armed_while_opening_and_an_empty_last_page() {
        let d = dir("armed-open");
        let mut v = server("/APM/LOGS", &[239 * 100]);
        v.empty_end = true;
        let (mut e, mut sh) = listed(&mut v);
        assert_eq!(sh.entries.as_ref().map(|v| v.len()), Some(1), "{:?}", sh.list_note);
        sh.jobs.push(Job::new(sh.entries.clone().unwrap()[0].clone(), d.join("x.bin")));
        let now = Instant::now();
        let sent = e.step(&mut sh, now);
        assert!(sent.iter().any(|r| r.0.opcode == op::OPEN_RO), "{sent:?}");
        sh.armed = true;
        for k in 1..300 {
            assert!(e.step(&mut sh, now + Duration::from_millis(10 * k)).is_empty(), "nothing asked while armed");
        }
        assert!(matches!(e.fetch.as_ref().unwrap().phase, Phase::Open(_)));
        sh.armed = false;
        run(&mut e, &mut sh, &mut v, 60.0);
        assert!(matches!(&sh.jobs[0].status, Status::Done(p) if std::fs::read(p).unwrap() == v.files[0].1));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A link to download over, for [`download_speed`].
    struct Link {
        name: &'static str,
        rate: f64,
        latency_ms: f64,
        paced: bool,
        loss: f64,
        burst_len: u32,
        size: usize,
    }

    const LINKS: [Link; 7] = [
        Link { name: "USB", rate: 2000.0, latency_ms: 1.0, paced: false, loss: 0.0, burst_len: 2000, size: 2_000_000 },
        Link {
            name: "USB, 4.6",
            rate: 2000.0,
            latency_ms: 1.0,
            paced: false,
            loss: 0.0,
            burst_len: 500,
            size: 2_000_000,
        },
        Link {
            name: "Wi-Fi 3% loss",
            rate: 2000.0,
            latency_ms: 5.0,
            paced: false,
            loss: 0.03,
            burst_len: 2000,
            size: 2_000_000,
        },
        Link {
            name: "radio 57600",
            rate: 21.9,
            latency_ms: 40.0,
            paced: true,
            loss: 0.0,
            burst_len: 2000,
            size: 100_000,
        },
        Link {
            name: "radio 1% loss",
            rate: 21.9,
            latency_ms: 40.0,
            paced: true,
            loss: 0.01,
            burst_len: 2000,
            size: 100_000,
        },
        Link {
            name: "radio 5% loss",
            rate: 21.9,
            latency_ms: 60.0,
            paced: true,
            loss: 0.05,
            burst_len: 2000,
            size: 100_000,
        },
        Link {
            name: "radio, 4.6",
            rate: 21.9,
            latency_ms: 40.0,
            paced: true,
            loss: 0.01,
            burst_len: 500,
            size: 100_000,
        },
    ];

    /// How long a download over `l` takes, the share of the link's capacity that
    /// was the log's bytes, and what it measured of the link.
    fn time_over(l: &Link, name: &str) -> (f64, f64, Speeds) {
        let d = dir(name);
        let mut v = server("/APM/LOGS", &[l.size]);
        (v.rate, v.latency_ms, v.paced, v.loss, v.burst_len) = (l.rate, l.latency_ms, l.paced, l.loss, l.burst_len);
        let (mut e, mut sh) = listed(&mut v);
        assert!(sh.entries.is_some(), "{}: {:?}", l.name, sh.list_note);
        sh.jobs.push(Job::new(sh.entries.clone().unwrap()[0].clone(), d.join("x.bin")));
        let t0 = v.secs();
        let mut now = Instant::now();
        let mut shown = 0;
        for _ in 0..360_000 {
            for r in e.step(&mut sh, now) {
                v.handle(&r.0);
            }
            let ended = e.disk();
            sh.ended(ended);
            if let Status::Running { done, .. } = sh.jobs[0].status {
                assert!(done >= shown, "{}: progress went back from {shown} to {done}", l.name);
                shown = done;
            }
            for p in v.tick() {
                e.on_frame(&p, now);
            }
            if !matches!(sh.jobs[0].status, Status::Queued | Status::Running { .. }) {
                break;
            }
            now += Duration::from_millis(10);
        }
        let secs = v.secs() - t0;
        assert!(
            matches!(&sh.jobs[0].status, Status::Done(p) if std::fs::read(p).unwrap() == v.files[0].1),
            "{}: {:?}",
            l.name,
            sh.jobs[0].status
        );
        std::fs::remove_dir_all(&d).unwrap();
        let speeds = sh.jobs[0].speeds.expect("measured");
        assert_eq!(
            speeds.by_bursts + speeds.by_reads,
            (l.size as u64).div_ceil(BLOCK) * BLOCK,
            "{}: every block counted once",
            l.name
        );
        (secs, l.size as f64 / (secs * l.rate * BLOCK as f64), speeds)
    }

    /// Downloads keep most of the link busy whatever it is, and come out exact: lossy
    /// Wi-Fi, and a radio whose bursts the vehicle paces to a third of it (reads fill it).
    /// Progress only ever goes up (it is blocks had, not where a burst is).
    #[test]
    fn downloads_use_the_link_well() {
        let wifi = Link {
            name: "Wi-Fi",
            rate: 2000.0,
            latency_ms: 5.0,
            paced: false,
            loss: 0.03,
            burst_len: 2000,
            size: 600_000,
        };
        let radio =
            Link { name: "radio", rate: 21.9, latency_ms: 40.0, paced: true, loss: 0.01, burst_len: 500, size: 40_000 };
        for (l, want) in [(wifi, 0.5), (radio, 0.7)] {
            let (_, used, speeds) = time_over(&l, &format!("well-{}", l.name));
            assert!(used >= want, "{}: {:.0}% of the link", l.name, used * 100.0);
            assert!(speeds.bursts.is_some() && speeds.reads.is_some(), "{}: both measured: {speeds:?}", l.name);
            if l.paced {
                // Paced bursts: most comes by reads, and they were measured the quicker.
                assert!(speeds.by_reads > speeds.by_bursts, "{speeds:?}");
                assert!(speeds.reads > speeds.bursts, "{speeds:?}");
            } else {
                assert!(speeds.by_bursts > speeds.by_reads, "{speeds:?}");
            }
        }
    }

    /// How long downloads take over typical links, and how much of each link they use.
    /// `cargo test --release -p strake download_speed -- --ignored --nocapture`
    #[test]
    #[ignore = "a benchmark: prints a table"]
    fn download_speed() {
        for (i, l) in LINKS.iter().enumerate() {
            let (secs, used, s) = time_over(l, &format!("speed{i}"));
            let kbs = l.size as f64 / secs / 1000.0;
            println!(
                "{:<15} {:>8.1} s {:>8.1} kB/s {:>5.0}% of the link; by bursts {:>4.0}%",
                l.name,
                secs,
                kbs,
                used * 100.0,
                100.0 * s.by_bursts as f64 / (s.by_bursts + s.by_reads) as f64
            );
        }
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

    /// One 10 ms tick of the engine and the server on a clock the caller keeps (where
    /// [`run`]'s starts afresh each call).
    fn tick(e: &mut Engine, sh: &mut Downloads, v: &mut Server, now: &mut Instant) {
        for r in e.step(sh, *now) {
            v.handle(&r.0);
        }
        let ended = e.disk();
        sh.ended(ended);
        for p in v.tick() {
            e.on_frame(&p, *now);
        }
        *now += Duration::from_millis(10);
    }

    /// Ticks until `done`, for at most `secs`: whether it came.
    fn until(
        e: &mut Engine,
        sh: &mut Downloads,
        v: &mut Server,
        now: &mut Instant,
        secs: f64,
        done: impl Fn(&Engine, &Downloads) -> bool,
    ) -> bool {
        for _ in 0..(secs * 100.0) as usize {
            if done(e, sh) {
                return true;
            }
            tick(e, sh, v, now);
        }
        done(e, sh)
    }

    fn ended(_: &Engine, sh: &Downloads) -> bool {
        !matches!(sh.jobs[0].status, Status::Queued | Status::Running { .. })
    }

    /// A vehicle that goes silent while reads are out: the download fails once nothing new
    /// has come for [`STALL`], rather than asking again without end.
    #[test]
    fn gives_up_on_silence_during_reads() {
        let d = dir("silent-reads");
        // Bursts over a lossy link leave holes, which reads fill.
        let mut v = server("/APM/LOGS", &[239 * 3000]);
        let (mut e, mut sh) = listed(&mut v);
        (v.rate, v.latency_ms, v.loss) = (2000.0, 5.0, 0.03);
        sh.jobs.push(Job::new(sh.entries.clone().unwrap()[0].clone(), d.join("z.bin")));
        let mut now = Instant::now();
        for _ in 0..12_000 {
            let sent = e.step(&mut sh, now);
            // Silent from the first reads on, both ways: they never reach the vehicle.
            if matches!(e.fetch.as_ref().map(|f| &f.phase), Some(Phase::Reads(ws)) if !ws.is_empty()) {
                v.loss = 1.0;
            }
            for r in sent {
                v.handle(&r.0);
            }
            let done = e.disk();
            sh.ended(done);
            for p in v.tick() {
                e.on_frame(&p, now);
            }
            now += Duration::from_millis(10);
            if ended(&e, &sh) {
                break;
            }
        }
        assert_eq!(v.loss, 1.0, "reads were out");
        assert!(matches!(&sh.jobs[0].status, Status::Failed(_)), "{:?}", sh.jobs[0].status);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Time spent opening the file isn't a stall: a vehicle busy for longer than [`STALL`]
    /// before the first open, and a link out for longer than it part way, and the download
    /// still goes on.
    #[test]
    fn opening_again_is_not_a_stall() {
        let d = dir("open-again");
        let mut v = server("/APM/LOGS", &[239 * 4000 + 1]);
        v.rate = 1000.0;
        let (mut e, mut sh) = listed(&mut v);
        sh.jobs.push(Job::new(sh.entries.clone().unwrap()[0].clone(), d.join("w.bin")));
        let mut now = Instant::now();
        // Another program uses the file for 22 s (the vehicle refuses each 3.5 s try).
        for _ in 0..22 {
            v.hold(0);
            until(&mut e, &mut sh, &mut v, &mut now, 1.0, |_, _| false);
        }
        assert!(e.fetch.as_ref().is_some_and(|f| !f.open && f.busy >= 6), "refused while the other uses it");
        let partway = |e: &Engine, _: &Downloads| e.fetch.as_ref().is_some_and(|f| f.open && f.got > 1000);
        assert!(until(&mut e, &mut sh, &mut v, &mut now, 30.0, partway), "{:?}", sh.jobs[0].status);
        // The link out for 25 s: nothing stepped meanwhile, the session ended on the vehicle.
        v.end_session();
        let cut = now;
        now += Duration::from_secs(25);
        e.reconnected(cut, now);
        assert!(until(&mut e, &mut sh, &mut v, &mut now, 120.0, ended), "ended");
        assert!(
            matches!(&sh.jobs[0].status, Status::Done(p) if std::fs::read(p).unwrap() == v.files[0].1),
            "{:?}",
            sh.jobs[0].status
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Sessions to reset again (after a reconnection) while armed, with a download and a
    /// deletion waiting: nothing is sent until the vehicle disarms (a listing would be).
    #[test]
    fn armed_after_reconnecting_asks_nothing() {
        let d = dir("armed-reset");
        let mut v = server("/APM/LOGS", &[239 * 100, 500]);
        let (mut e, mut sh) = listed(&mut v);
        let entries = sh.entries.clone().unwrap();
        sh.jobs.push(Job::new(entries[0].clone(), d.join("x.bin")));
        sh.delete.push(entries[1].id);
        sh.armed = true;
        e.reset = Reset::No;
        let now = Instant::now();
        for k in 0..300 {
            let sent = e.step(&mut sh, now + Duration::from_millis(10 * k));
            assert!(sent.is_empty(), "nothing asked while armed: {sent:?}");
        }
        sh.want_list = true;
        let sent = e.step(&mut sh, now + Duration::from_secs(3));
        assert!(sent.iter().any(|r| r.0.opcode == op::RESET), "a listing resets first: {sent:?}");
        sh.armed = false;
        run(&mut e, &mut sh, &mut v, 60.0);
        assert!(matches!(&sh.jobs[0].status, Status::Done(p) if std::fs::read(p).unwrap() == v.files[0].1));
        assert_eq!(v.files.len(), 1, "deleted once disarmed");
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
