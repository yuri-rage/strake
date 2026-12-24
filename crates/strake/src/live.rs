//! Live MAVLink: a log that fills as a vehicle (SITL, or one on the bench) sends telemetry.
//!
//! A thread owns the socket and a [`tlog::Decoder`]. Every frame received is written to a
//! recording (an ordinary .tlog), and every so often the thread makes a complete
//! [`Log`] of what has come so far, with its tracks, and hands it to the app, which swaps it
//! in under the same log id (`LoadedLog::replace`). Panes never see a log change under them.
//!
//! Strake listens. The one exception is **Request rates…**, which the user starts: it sends
//! COMMAND_LONG MAV_CMD_SET_MESSAGE_INTERVAL, one per message asked for, and nothing else
//! (no HEARTBEAT, RC_CHANNELS_OVERRIDE or MANUAL_CONTROL, the messages that make ArduPilot
//! count a ground station as present for its failsafes). `send_rate` is the only place
//! that sends. Strake isn't a ground station, so it doesn't use their ids (255/190 is
//! MAVProxy's, Mission Planner's and QGC's): see `our_sysid`.

use crate::state::{Bg, LogId};

mod rates;
use crate::util::Track;
use logcore::Log;
pub use rates::{rates_window, RatesDialog};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where telemetry comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Listen for UDP datagrams on this address (`0.0.0.0:14550`).
    Udp(String),
    /// Connect to a TCP server (`127.0.0.1:5760`, SITL's first serial port).
    Tcp(String),
    /// A serial port (`/dev/ttyACM0`, `COM3`) at a baud rate: a USB cable or a radio.
    Serial(String, u32),
}

/// The baud rate when none is given: ArduPilot's USB and telemetry radios' common rate
/// (USB ignores it).
pub const DEFAULT_BAUD: u32 = 115_200;

impl Source {
    /// `udp:14550`, `udp:0.0.0.0:14550`, `tcp:127.0.0.1:5760`, `tcp:5760` (localhost),
    /// `serial:/dev/ttyACM0`, `serial:COM3:57600` (the baud last; 115200 if left out).
    pub fn parse(s: &str) -> Result<Source, String> {
        let s = s.trim();
        let (kind, rest) =
            s.split_once(':').ok_or("expected udp:PORT, udp:HOST:PORT, tcp:HOST:PORT or serial:DEVICE[:BAUD]")?;
        if kind.eq_ignore_ascii_case("serial") {
            let (dev, baud) = match rest.rsplit_once(':') {
                Some((d, b)) if !d.is_empty() && b.chars().all(|c| c.is_ascii_digit()) && !b.is_empty() => {
                    (d, b.parse::<u32>().map_err(|_| format!("bad baud rate \"{b}\""))?)
                }
                _ => (rest, DEFAULT_BAUD),
            };
            if dev.trim().is_empty() {
                return Err("missing the serial device (/dev/ttyACM0, COM3)".into());
            }
            if baud == 0 {
                return Err("the baud rate can't be 0".into());
            }
            return Ok(Source::Serial(dev.trim().to_string(), baud));
        }
        let addr = |default_host: &str| -> Result<String, String> {
            let full = if rest.contains(':') { rest.to_string() } else { format!("{default_host}:{rest}") };
            let (_, port) = full.rsplit_once(':').ok_or("missing port")?;
            port.parse::<u16>().map_err(|_| format!("bad port \"{port}\""))?;
            Ok(full)
        };
        match kind.to_ascii_lowercase().as_str() {
            "udp" => Ok(Source::Udp(addr("0.0.0.0")?)),
            "tcp" => Ok(Source::Tcp(addr("127.0.0.1")?)),
            k => Err(format!("unknown kind \"{k}\": use udp, tcp or serial")),
        }
    }

    /// As [`Source::parse`] reads it back.
    pub fn spec(&self) -> String {
        match self {
            Source::Udp(a) => format!("udp:{a}"),
            Source::Tcp(a) => format!("tcp:{a}"),
            Source::Serial(d, b) => format!("serial:{d}:{b}"),
        }
    }

    /// A short name for the log: `udp:14550`, `tcp:127.0.0.1:5760`.
    pub fn name(&self) -> String {
        match self {
            Source::Udp(a) => match a.strip_prefix("0.0.0.0:") {
                Some(port) => format!("udp:{port}"),
                None => format!("udp:{a}"),
            },
            Source::Tcp(a) => format!("tcp:{a}"),
            Source::Serial(d, _) => d.rsplit(['/', '\\']).next().unwrap_or(d).to_string(),
        }
    }

    /// Whether a cut link is tried again (a TCP server restarting, a USB cable replugged);
    /// UDP just waits for the next datagram.
    fn reconnects(&self) -> bool {
        !matches!(self, Source::Udp(_))
    }
}

/// The serial ports this computer has, for the Connect dialog.
pub fn serial_ports() -> Vec<String> {
    let mut v: Vec<String> =
        serialport::available_ports().unwrap_or_default().into_iter().map(|p| p.port_name).collect();
    v.sort();
    v
}

/// Write out what the recording holds; the first failure (a full disk) is kept and shown
/// in Info, as a failed write is.
fn flush_recording(rec: &mut std::io::BufWriter<std::fs::File>, rec_err: &mut Option<String>, stats: &mut Stats) {
    if let Err(e) = rec.flush() {
        if rec_err.is_none() {
            *rec_err = Some(e.to_string());
            stats.rec_err = rec_err.clone();
        }
    }
}

/// How the link is doing, as of the last update.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub frames: u64,
    pub bytes: u64,
    pub bad_crc: usize,
    /// Exact copies of frames dropped (the same telemetry sent to this port twice).
    pub duplicates: u64,
    /// Frames a second, over the last few seconds.
    pub rate: f64,
    pub last_rx: Option<Instant>,
    /// Who sent the last datagram (UDP), or the server (TCP).
    pub peer: Option<SocketAddr>,
    /// Times the link was cut and connected again.
    pub reconnects: u32,
    /// Writing the recording failed (a full disk): what is received is no longer saved.
    pub rec_err: Option<String>,
}

/// What the app asks of a running link, besides stopping.
#[derive(Default)]
pub struct Control {
    /// Drop everything received so far (the session's start stays the time zero).
    pub clear: AtomicBool,
    /// Keep only the last this many seconds (0: everything).
    pub window_s: AtomicU32,
    /// Set while a cut link is being connected again: since when, and the last error.
    pub reconnecting: Mutex<Option<(Instant, String)>>,
    /// An update sent that the UI hasn't taken from the channel yet: no other is built
    /// meanwhile, so a busy UI (a file dialog open) doesn't pile up copies of the log.
    pub unread: AtomicBool,
}

/// The state of a live log, kept with it (`LoadedLog::live`).
pub struct Link {
    pub source: Source,
    pub recording: PathBuf,
    pub stats: Stats,
    /// Why it ended; None while it runs.
    pub ended: Option<String>,
    stop: Arc<AtomicBool>,
    /// Rate requests and their answers, shared with the thread.
    pub rates: Arc<Mutex<Rates>>,
    /// Clear, the rolling window, and reconnecting.
    pub control: Arc<Control>,
}

/// A message rate to ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rate {
    Hz(f64),
    /// The vehicle's own rate (its SRn_ parameters).
    Default,
    Off,
}

impl Rate {
    /// MAV_CMD_SET_MESSAGE_INTERVAL's interval: µs, 0 for the default, -1 for off.
    fn interval_us(self) -> f32 {
        match self {
            Rate::Hz(hz) => (1e6 / hz) as f32,
            Rate::Default => 0.0,
            Rate::Off => -1.0,
        }
    }

    /// `25` (Hz), `default`, `off` (or 0); None for blank, Err for anything else.
    pub fn parse(s: &str) -> Result<Option<Rate>, String> {
        let s = s.trim().to_ascii_lowercase();
        match s.as_str() {
            "" => Ok(None),
            "default" | "def" | "d" => Ok(Some(Rate::Default)),
            "off" => Ok(Some(Rate::Off)),
            _ => match s.trim_end_matches("hz").trim().parse::<f64>() {
                Ok(0.0) => Ok(Some(Rate::Off)),
                Ok(v) if v > 0.0 && v <= 1000.0 => Ok(Some(Rate::Hz(v))),
                _ => Err(format!("\"{s}\": give Hz, default or off")),
            },
        }
    }

    pub fn label(self) -> String {
        match self {
            Rate::Hz(hz) => format!("{hz} Hz"),
            Rate::Default => "default".into(),
            Rate::Off => "off".into(),
        }
    }
}

/// Where a rate request stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RateState {
    Queued,
    /// Sent; waiting for COMMAND_ACK.
    Sent(Instant),
    /// COMMAND_ACK's result: 0 accepted, 2 denied (unknown message, or too fast), …
    Answered(u8),
    NoReply,
    /// It couldn't be sent (no address for the vehicle yet, or the network refused).
    SendFailed,
}

impl RateState {
    pub fn label(self) -> &'static str {
        match self {
            RateState::Queued | RateState::Sent(_) => "sending…",
            RateState::Answered(0) => "accepted",
            RateState::Answered(1) => "temporarily rejected",
            RateState::Answered(2) => "denied",
            RateState::Answered(3) => "unsupported",
            RateState::Answered(4) => "failed",
            RateState::Answered(_) => "refused",
            RateState::NoReply => "no reply",
            RateState::SendFailed => "not sent",
        }
    }
}

#[derive(Clone, Debug)]
pub struct RateRow {
    pub msgid: u32,
    pub name: String,
    pub rate: Rate,
    pub state: RateState,
}

/// The rate requests of a live link, and the vehicle they go to.
#[derive(Default, Debug)]
pub struct Rates {
    pub rows: Vec<RateRow>,
    /// The vehicle's system and component, from its HEARTBEAT.
    pub vehicle: Option<(u8, u8)>,
    /// The system id Strake sends as, once chosen (component `OUR_COMP`).
    pub ours: Option<u8>,
}

impl Link {
    pub fn running(&self) -> bool {
        self.ended.is_none()
    }

    /// Ask the thread to stop: it sends a last update and `Bg::LiveEnded`.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Link {
    /// A closed log stops its connection.
    fn drop(&mut self) {
        self.stop();
    }
}

/// A new copy of a live log, made on the receiving thread.
pub struct Update {
    pub log: Box<Log>,
    pub track: Arc<Track>,
    pub gps: Arc<Vec<Track>>,
    pub stats: Stats,
}

/// Where recordings go: `recordings` in the data folder.
pub fn recordings_dir() -> Option<PathBuf> {
    crate::dirs::data_dir().map(|d| d.join("recordings"))
}

/// The recording's file: the local time it started and the source.
fn recording_path(dir: &std::path::Path, source: &Source) -> PathBuf {
    let now = jiff::Timestamp::now();
    let offset = jiff::tz::TimeZone::try_system().map_or(0, |tz| tz.to_offset(now).seconds() as i64);
    let local = now.as_second() + offset;
    let (y, m, d) = crate::util::civil_from_days(local.div_euclid(86_400));
    let s = local.rem_euclid(86_400);
    let when = format!("{y:04}-{m:02}-{d:02}_{:02}-{:02}-{:02}", s / 3600, s / 60 % 60, s % 60);
    let what: String = source.name().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    // A second connection within the same second gets its own file.
    (1..)
        .map(
            |k| {
                if k == 1 {
                    dir.join(format!("{when}_{what}.tlog"))
                } else {
                    dir.join(format!("{when}_{what}_{k}.tlog"))
                }
            },
        )
        .find(|p| !p.exists())
        .expect("a free name")
}

/// Snapshots are made at most five times a second, and building them may take at most a
/// fifth of the time: as a session grows and each copy costs more, they come less often.
pub(crate) fn next_delay(last_build: Duration) -> Duration {
    const FASTEST: Duration = Duration::from_millis(200);
    const SHARE: f64 = 0.2;
    FASTEST.max(last_build.div_f64(SHARE))
}

/// The plots' time range following the newest data at `newest`, `width` wide: the newest
/// data near the right edge.
pub(crate) fn follow_view(newest: f64, width: f64) -> (f64, f64) {
    (newest - 0.95 * width, newest + 0.05 * width)
}

enum Conn {
    Udp(UdpSocket),
    Tcp(TcpStream),
    /// The port, and reads in a row that came back empty at once rather than after the
    /// wait: a USB adapter unplugged reads as end of file on some systems.
    Serial(Box<dyn serialport::SerialPort>, u8),
}

/// How long a read waits: short while rate requests are waiting to go (so each goes as
/// soon as the last is answered), longer otherwise.
const READ_WAIT: Duration = Duration::from_millis(100);
const READ_WAIT_BUSY: Duration = Duration::from_millis(10);

impl Conn {
    fn open(source: &Source, stop: &AtomicBool) -> Result<Conn, String> {
        let resolve = |a: &str| -> Result<SocketAddr, String> {
            a.to_socket_addrs().map_err(|e| format!("{a}: {e}"))?.next().ok_or_else(|| format!("{a}: no address"))
        };
        let timeout = Some(READ_WAIT);
        match source {
            Source::Udp(a) => {
                let s = UdpSocket::bind(resolve(a)?).map_err(|e| format!("can't listen on {a}: {e}"))?;
                s.set_read_timeout(timeout).map_err(|e| e.to_string())?;
                Ok(Conn::Udp(s))
            }
            Source::Tcp(a) => {
                // Tried for 5 s, in short attempts, so Stop is heard meanwhile.
                let to = resolve(a)?;
                let until = Instant::now() + Duration::from_secs(5);
                let s = loop {
                    match TcpStream::connect_timeout(&to, Duration::from_millis(250)) {
                        Ok(s) => break s,
                        Err(_) if stop.load(Ordering::Relaxed) => return Err("stopped".into()),
                        Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(100)),
                        Err(e) => return Err(format!("can't connect to {a}: {e}")),
                    }
                };
                s.set_read_timeout(timeout).map_err(|e| e.to_string())?;
                Ok(Conn::Tcp(s))
            }
            Source::Serial(dev, baud) => serialport::new(dev, *baud)
                .timeout(READ_WAIT)
                .open()
                .map(|p| Conn::Serial(p, 0))
                .map_err(|e| format!("can't open {dev}: {e}")),
        }
    }

    fn set_wait(&mut self, d: Duration) {
        let _ = match self {
            Conn::Udp(s) => s.set_read_timeout(Some(d)).map_err(|e| e.to_string()),
            Conn::Tcp(s) => s.set_read_timeout(Some(d)).map_err(|e| e.to_string()),
            Conn::Serial(s, _) => s.set_timeout(d).map_err(|e| e.to_string()),
        };
    }

    /// Bytes received, and from where; Ok(None) when nothing came in the timeout.
    fn read(&mut self, buf: &mut [u8]) -> Result<Option<(usize, Option<SocketAddr>)>, String> {
        let r = match self {
            Conn::Udp(s) => s.recv_from(buf).map(|(n, a)| (n, Some(a))),
            Conn::Tcp(s) => match s.read(buf) {
                Ok(0) => return Err("the connection was closed".into()),
                r => r.map(|n| (n, s.peer_addr().ok())),
            },
            Conn::Serial(s, empty) => {
                let (t, wait) = (Instant::now(), s.timeout());
                match s.read(buf) {
                    Ok(0) if t.elapsed() < wait / 2 => {
                        *empty += 1;
                        if *empty >= 3 {
                            return Err("the serial port was closed".into());
                        }
                        return Ok(None);
                    }
                    Ok(0) => {
                        // A read that waited its time out: a quiet port, not a closed one.
                        *empty = 0;
                        return Ok(None);
                    }
                    r => {
                        *empty = 0;
                        r.map(|n| (n, None))
                    }
                }
            }
        };
        match r {
            Ok(x) => Ok(Some(x)),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Start receiving from `source` for log `id`: updates and the end arrive on `tx`.
pub fn start(
    source: Source,
    id: LogId,
    dialect: Arc<tlog::Dialect>,
    tx: Sender<Bg>,
    ctx: egui::Context,
) -> Result<Link, String> {
    let dir = recordings_dir().ok_or("no data folder for the recording")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let recording = recording_path(&dir, &source);
    let stop = Arc::new(AtomicBool::new(false));
    let link = Link {
        source: source.clone(),
        recording: recording.clone(),
        stats: Stats::default(),
        ended: None,
        stop: stop.clone(),
        rates: Arc::new(Mutex::new(Rates::default())),
        control: Arc::new(Control::default()),
    };
    let rates = link.rates.clone();
    let control = link.control.clone();
    std::thread::Builder::new()
        .name(format!("live {}", source.name()))
        .spawn(move || {
            let reason = crate::util::guarded("The live connection", || {
                Ok::<_, String>(run(&source, &recording, &dialect, &stop, &rates, &control, |u| {
                    let _ = tx.send(Bg::Live(id, Box::new(u)));
                    ctx.request_repaint();
                }))
            })
            .unwrap_or_else(|e| e);
            let _ = tx.send(Bg::LiveEnded(id, reason));
            ctx.request_repaint();
        })
        .map_err(|e| e.to_string())?;
    Ok(link)
}

/// Receive until stopped or the link fails; returns why it ended.
fn run(
    source: &Source,
    recording: &std::path::Path,
    dialect: &tlog::Dialect,
    stop: &AtomicBool,
    rates: &Mutex<Rates>,
    control: &Control,
    mut send: impl FnMut(Update),
) -> String {
    let mut conn = match Conn::open(source, stop) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let mut rec = match std::fs::File::create(recording) {
        Ok(f) => std::io::BufWriter::new(f),
        Err(e) => return format!("can't write the recording {}: {e}", recording.display()),
    };
    let mut dec = tlog::Decoder::new();
    let mut stats = Stats::default();
    let mut buf = vec![0u8; 65536];
    let mut next_snapshot = Instant::now();
    let mut snapped = 0u64;
    // Frame counts a second ago and now, for the rate.
    let mut rate_mark = (Instant::now(), 0u64);
    let mut rec_err: Option<String> = None;
    // Where each sender's heartbeats come from (UDP): the vehicle's is where requests go.
    let mut peers: std::collections::HashMap<(u8, u8), Option<SocketAddr>> = Default::default();
    let mut seq = 0u8;
    // After a request had no reply, a pause, so a late answer can't pass for the next's.
    let mut quiet_until = Instant::now();
    // Every system id heard on the link, so ours is none of them.
    let mut heard = [false; 256];
    let mut ours: Option<u8> = None;
    let mut wait = READ_WAIT;
    let now_us =
        || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as i64);
    let snapshot = |dec: &mut tlog::Decoder,
                    stats: &mut Stats,
                    rec: &mut std::io::BufWriter<std::fs::File>,
                    rec_err: &mut Option<String>| {
        flush_recording(rec, rec_err, stats);
        // Clear, and the rolling window: rows older go before the copy, so it costs no
        // more than the window holds. Taken at once, so a Clear asked for meanwhile isn't
        // lost: it waits for the next snapshot.
        let cleared = control.clear.swap(false, Ordering::Relaxed);
        if cleared {
            dec.trim_before(now_us() + 1);
        }
        let window = control.window_s.load(Ordering::Relaxed);
        if window > 0 {
            dec.trim_before(now_us() - window as i64 * 1_000_000);
        }
        let mut log = match dec.log(dialect) {
            Ok(l) => l,
            // Cleared with nothing new since: an empty log, so the old one goes at once.
            Err(_) if cleared => logcore::Log::new(logcore::LogFormat::Tlog),
            Err(_) => return None,
        };
        log.path = Some(recording.to_path_buf());
        log.file_size = stats.bytes;
        let track = Arc::new(Track::from_log(&log));
        let gps = Arc::new(Track::gps_tracks(&log, &track.source));
        Some(Update { log: Box::new(log), track, gps, stats: stats.clone() })
    };
    let reason = loop {
        if stop.load(Ordering::Relaxed) {
            break "stopped".to_string();
        }
        match conn.read(&mut buf) {
            Ok(Some((n, peer))) => {
                let now_us = now_us();
                let stamp = (now_us as u64).to_be_bytes();
                let mut acks = Vec::new();
                let dec_primary = dec.primary();
                dec.push_bytes(&buf[..n], now_us, dialect, |frame| {
                    if rec_err.is_none() {
                        if let Err(e) = rec.write_all(&stamp).and_then(|_| rec.write_all(frame)) {
                            rec_err = Some(e.to_string());
                            stats.rec_err = rec_err.clone();
                        }
                    }
                    if let Some((id, sys, comp, _)) = tlog::frame_parts(frame) {
                        heard[sys as usize] = true;
                        if id == 0 {
                            peers.insert((sys, comp), peer);
                        }
                    }
                    if let Some(result) = ack(frame, dec_primary, ours) {
                        acks.push(result);
                    }
                });
                if !acks.is_empty() {
                    let mut r = lock(rates);
                    for result in acks {
                        if let Some(row) = r.rows.iter_mut().find(|r| matches!(r.state, RateState::Sent(_))) {
                            row.state = RateState::Answered(result);
                        }
                    }
                }
                stats.bytes += n as u64;
                stats.last_rx = Some(Instant::now());
                stats.peer = peer;
            }
            Ok(None) => {}
            Err(e) if !source.reconnects() => break e,
            Err(e) => {
                // A cut TCP link or serial port: what came stays, and the same session goes
                // on once it is back (the server restarted, the cable was replugged).
                *control.reconnecting.lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), e));
                if let Some(u) =
                    snapshot(&mut dec, &mut stats, &mut rec, &mut rec_err).filter(|_| stats.frames > snapped)
                {
                    send(u);
                    snapped = stats.frames;
                }
                dec.drop_partial();
                let back = loop {
                    if stop.load(Ordering::Relaxed) {
                        break None;
                    }
                    let tried = Instant::now();
                    match Conn::open(source, stop) {
                        Ok(c) => break Some(c),
                        Err(e) => {
                            *control.reconnecting.lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), e));
                            // A try a second at most: a serial port fails at once, while TCP
                            // has already waited out its connect timeout.
                            let left = Duration::from_secs(1).saturating_sub(tried.elapsed());
                            for _ in 0..left.as_millis().div_ceil(100) {
                                if stop.load(Ordering::Relaxed) {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(100));
                            }
                        }
                    }
                };
                *control.reconnecting.lock().unwrap_or_else(|p| p.into_inner()) = None;
                match back {
                    Some(c) => {
                        conn = c;
                        wait = READ_WAIT;
                        stats.reconnects += 1;
                    }
                    None => break "stopped".to_string(),
                }
            }
        }
        stats.frames = dec.frames();
        stats.bad_crc = dec.bad_crc();
        stats.duplicates = dec.duplicates();
        // The vehicle as the log has it (by its HEARTBEAT; not a GCS, companion computer,
        // gimbal, camera, …), found at the first snapshot that has one.
        // Requests waiting, read under the one lock a pass takes (none before a vehicle).
        let mut busy = false;
        if let Some(target) = dec.primary() {
            let to = peers.get(&target).copied().flatten();
            let mut r = lock(rates);
            busy = r.rows.iter().any(|r| matches!(r.state, RateState::Queued | RateState::Sent(_)));
            r.vehicle = Some(target);
            // One request at a time, so each answer is known to be its own (COMMAND_ACK
            // names the command, not the message).
            let waiting = r.rows.iter_mut().find(|r| matches!(r.state, RateState::Sent(_)));
            match waiting {
                Some(row) => {
                    if matches!(row.state, RateState::Sent(t) if t.elapsed() > Duration::from_millis(1500)) {
                        row.state = RateState::NoReply;
                        quiet_until = Instant::now() + Duration::from_secs(1);
                    }
                }
                None if Instant::now() < quiet_until => {}
                None => {
                    if let Some(i) = r.rows.iter().position(|r| r.state == RateState::Queued) {
                        seq = seq.wrapping_add(1);
                        // Chosen at the first request, then kept for the session.
                        let sys = *ours.get_or_insert_with(|| our_sysid(&heard));
                        r.ours = Some(sys);
                        let row = &mut r.rows[i];
                        row.state = RateState::Sent(Instant::now());
                        let (msgid, rate) = (row.msgid, row.rate);
                        // Sent without the lock: a stalled link mustn't stall the UI, which
                        // reads the rows every frame.
                        drop(r);
                        if send_rate(&mut conn, to, dialect, seq, (sys, target), msgid, rate).is_err() {
                            // A failed send is that row's answer; the connection goes on.
                            let mut r = lock(rates);
                            if let Some(row) = r.rows.iter_mut().find(|r| matches!(r.state, RateState::Sent(_))) {
                                row.state = RateState::SendFailed;
                            }
                        }
                    }
                }
            }
        }
        // A quick read while requests wait, so each goes out once the last is answered.
        let want = if busy { READ_WAIT_BUSY } else { READ_WAIT };
        if want != wait {
            conn.set_wait(want);
            wait = want;
        }
        let now = Instant::now();
        if now.duration_since(rate_mark.0) >= Duration::from_secs(1) {
            stats.rate = (stats.frames - rate_mark.1) as f64 / now.duration_since(rate_mark.0).as_secs_f64();
            rate_mark = (now, stats.frames);
        }
        // A Clear asked for goes through even with nothing new.
        let cleared = control.clear.load(Ordering::Relaxed);
        let unread = control.unread.load(Ordering::Relaxed);
        if (stats.frames > snapped || cleared) && now >= next_snapshot && !unread {
            let t = Instant::now();
            if let Some(u) = snapshot(&mut dec, &mut stats, &mut rec, &mut rec_err) {
                control.unread.store(true, Ordering::Relaxed);
                send(u);
            }
            snapped = stats.frames;
            next_snapshot = Instant::now() + next_delay(t.elapsed());
        }
    };
    if let Some(u) = snapshot(&mut dec, &mut stats, &mut rec, &mut rec_err).filter(|_| stats.frames > snapped) {
        send(u);
    }
    flush_recording(&mut rec, &mut rec_err, &mut stats);
    match rec_err {
        Some(e) => format!("{reason} (the recording failed: {e})"),
        None => reason,
    }
}

/// Strake's component id: MAV_COMP_ID_LOG ("Logging component"), which is what it is.
const OUR_COMP: u8 = 155;
const MAV_CMD_SET_MESSAGE_INTERVAL: u16 = 511;

/// The system id to send as: 254 and down, skipping every id heard on the link (MAVLink
/// reserves none for a tool like this, so it avoids whatever is actually there). Not 255,
/// the ground stations' id, nor 0 (broadcast).
fn our_sysid(heard: &[bool; 256]) -> u8 {
    (1..=254u8).rev().find(|&s| !heard[s as usize]).unwrap_or(254)
}

/// The result of a COMMAND_ACK for SET_MESSAGE_INTERVAL from the vehicle to us.
fn ack(frame: &[u8], vehicle: Option<(u8, u8)>, ours: Option<u8>) -> Option<u8> {
    let (id, sys, comp, p) = tlog::frame_parts(frame)?;
    // MAVLink 2 cuts trailing zeros: missing bytes are zeros.
    let byte = |i: usize| p.get(i).copied().unwrap_or(0);
    // COMMAND_ACK: command (u16) at 0, result at 2; target system and component at 8 and 9
    // (extensions: 0 when the vehicle leaves them out). Another program's ACKs (MAVProxy's,
    // to 255) aren't ours.
    (id == 77
        && ours.is_some()
        && vehicle == Some((sys, comp))
        && u16::from_le_bytes([byte(0), byte(1)]) == MAV_CMD_SET_MESSAGE_INTERVAL
        && (byte(8) == 0 || Some(byte(8)) == ours)
        && matches!(byte(9), 0 | OUR_COMP))
    .then(|| byte(2))
}

/// The rate requests, even if a thread holding them panicked.
pub(crate) fn lock(rates: &Mutex<Rates>) -> std::sync::MutexGuard<'_, Rates> {
    rates.lock().unwrap_or_else(|e| e.into_inner())
}

/// Send one MAV_CMD_SET_MESSAGE_INTERVAL: the only thing Strake ever sends.
fn send_rate(
    conn: &mut Conn,
    to: Option<SocketAddr>,
    dialect: &tlog::Dialect,
    seq: u8,
    (sys, target): (u8, (u8, u8)),
    msgid: u32,
    rate: Rate,
) -> Result<(), String> {
    let params = [msgid as f32, rate.interval_us(), 0.0, 0.0, 0.0, 0.0, 0.0];
    let frame = tlog::command_long(dialect, sys, OUR_COMP, seq, target, MAV_CMD_SET_MESSAGE_INTERVAL, params)
        .ok_or("the MAVLink definitions have no COMMAND_LONG")?;
    match conn {
        Conn::Udp(s) => {
            let to = to.ok_or("no address to send to")?;
            s.send_to(&frame, to).map(|_| ()).map_err(|e| e.to_string())
        }
        Conn::Tcp(s) => s.write_all(&frame).map_err(|e| e.to_string()),
        Conn::Serial(s, _) => s.write_all(&frame).map_err(|e| e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_parse() {
        assert_eq!(Source::parse("udp:14550"), Ok(Source::Udp("0.0.0.0:14550".into())));
        assert_eq!(Source::parse("UDP:127.0.0.1:14551"), Ok(Source::Udp("127.0.0.1:14551".into())));
        assert_eq!(Source::parse("tcp:5760"), Ok(Source::Tcp("127.0.0.1:5760".into())));
        assert_eq!(Source::parse("tcp:sitl.local:5760"), Ok(Source::Tcp("sitl.local:5760".into())));
        assert_eq!(Source::parse("serial:/dev/ttyACM0"), Ok(Source::Serial("/dev/ttyACM0".into(), 115_200)));
        assert_eq!(Source::parse("serial:COM3:57600"), Ok(Source::Serial("COM3".into(), 57_600)));
        assert_eq!(Source::parse("serial:/dev/ttyUSB0:921600").unwrap().name(), "ttyUSB0");
        assert!(Source::parse("serial:").is_err());
        assert!(Source::parse("serial:COM3:0").is_err());
        let s = Source::Serial("/dev/ttyACM0".into(), 57_600);
        assert_eq!(Source::parse(&s.spec()), Ok(s));
        assert!(Source::parse("udp:port").is_err());
        assert!(Source::parse("14550").is_err());
        assert_eq!(Source::parse("udp:14550").unwrap().name(), "udp:14550");
        let s = Source::Tcp("127.0.0.1:5760".into());
        assert_eq!(Source::parse(&s.spec()), Ok(s));
    }

    #[test]
    fn snapshots_slow_down_as_they_take_longer() {
        assert_eq!(next_delay(Duration::from_millis(5)), Duration::from_millis(200));
        assert_eq!(next_delay(Duration::from_millis(40)), Duration::from_millis(200));
        assert_eq!(next_delay(Duration::from_millis(100)), Duration::from_millis(500));
    }

    #[test]
    fn the_view_keeps_the_newest_data_at_the_right() {
        assert_eq!(follow_view(100.0, 20.0), (81.0, 101.0));
    }

    #[test]
    fn our_id_is_one_nobody_uses() {
        let mut heard = [false; 256];
        assert_eq!(our_sysid(&heard), 254);
        heard[255] = true;
        heard[254] = true;
        heard[253] = true;
        heard[1] = true;
        assert_eq!(our_sysid(&heard), 252);
    }

    #[test]
    fn rates_parse() {
        assert_eq!(Rate::parse(" 25 "), Ok(Some(Rate::Hz(25.0))));
        assert_eq!(Rate::parse("10 Hz"), Ok(Some(Rate::Hz(10.0))));
        assert_eq!(Rate::parse("0"), Ok(Some(Rate::Off)));
        assert_eq!(Rate::parse("Default"), Ok(Some(Rate::Default)));
        assert_eq!(Rate::parse(""), Ok(None));
        assert!(Rate::parse("-3").is_err());
        assert!(Rate::parse("fast").is_err());
        assert_eq!(Rate::Hz(50.0).interval_us(), 20_000.0);
        assert_eq!(Rate::Default.interval_us(), 0.0);
        assert_eq!(Rate::Off.interval_us(), -1.0);
    }

    /// Rate requests go to the vehicle whose heartbeats arrive, one at a time, as
    /// SET_MESSAGE_INTERVAL commands and nothing else; each answer lands on its row.
    #[test]
    fn rate_requests_reach_the_vehicle() {
        let dialect = tlog::Dialect::bundled();
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let dir = std::env::temp_dir().join(format!("strake-rates-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rates = Arc::new(Mutex::new(Rates::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, rates2, rec, source) =
            (stop.clone(), rates.clone(), dir.join("r.tlog"), Source::Udp(addr.to_string()));
        let h = std::thread::spawn(move || {
            let control = Control::default();
            run(&source, &rec, dialect, &stop2, &rates2, &control, |_| control.unread.store(false, Ordering::Relaxed))
        });
        std::thread::sleep(Duration::from_millis(150));

        // A copter, system 1, with its GCS (another HEARTBEAT, type GCS) and a companion
        // computer on system 254 on the same link: Strake must take neither id.
        let vehicle = UdpSocket::bind("127.0.0.1:0").unwrap();
        vehicle.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let hb = |ty: u8, ap: u8| {
            let mut p = 0u32.to_le_bytes().to_vec();
            p.extend([ty, ap, 0, 4, 3]);
            p
        };
        let gcs = tlog::encode(dialect, 0, 255, 190, 0, &hb(6, 8)).unwrap();
        let copter = tlog::encode(dialect, 0, 1, 1, 0, &hb(2, 3)).unwrap();
        let companion = tlog::encode(dialect, 0, 254, 191, 0, &hb(18, 8)).unwrap();
        vehicle.send_to(&gcs, addr).unwrap();
        vehicle.send_to(&companion, addr).unwrap();
        vehicle.send_to(&copter, addr).unwrap();
        lock(&rates).rows = [(30, Rate::Hz(50.0)), (74, Rate::Default), (9_999, Rate::Off)]
            .into_iter()
            .map(|(msgid, rate)| RateRow { msgid, name: String::new(), rate, state: RateState::Queued })
            .collect();

        // The vehicle answers: accepted, accepted, denied (an unknown message).
        let mut got = Vec::new();
        let mut buf = [0u8; 300];
        let until = Instant::now() + Duration::from_secs(3);
        // Its frames are numbered, as a real vehicle's are (Strake drops exact repeats).
        let mut vseq = 0u8;
        let mut next = || {
            vseq = vseq.wrapping_add(1);
            vseq
        };
        while got.len() < 3 && Instant::now() < until {
            vehicle.send_to(&tlog::encode(dialect, 0, 1, 1, next(), &hb(2, 3)).unwrap(), addr).unwrap();
            let Ok((n, _)) = vehicle.recv_from(&mut buf) else { continue };
            let (id, sys, comp, p) = tlog::frame_parts(&buf[..n]).unwrap();
            assert_eq!((id, sys, comp), (76, 253, 155), "only COMMAND_LONG, as 253 (254 and 255 are taken) / LOG");
            let mut p = p.to_vec();
            p.resize(33, 0);
            let f = |i: usize| f32::from_le_bytes(p[i * 4..i * 4 + 4].try_into().unwrap());
            assert_eq!(u16::from_le_bytes([p[28], p[29]]), 511);
            assert_eq!((p[30], p[31]), (1, 1), "to the copter, not the GCS");
            got.push((f(0), f(1)));
            let result = if f(0) == 9_999.0 { 2 } else { 0 };
            // An ACK to the GCS first (a command of its own): not ours, so ignored.
            let mut theirs = 511u16.to_le_bytes().to_vec();
            theirs.extend([4, 0, 0, 0, 0, 0, 255, 190]);
            vehicle.send_to(&tlog::encode(dialect, 77, 1, 1, next(), &theirs).unwrap(), addr).unwrap();
            let mut ack = 511u16.to_le_bytes().to_vec();
            ack.extend([result, 0, 0, 0, 0, 0, sys, comp]);
            vehicle.send_to(&tlog::encode(dialect, 77, 1, 1, next(), &ack).unwrap(), addr).unwrap();
        }
        std::thread::sleep(Duration::from_millis(250));
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        assert_eq!(got, [(30.0, 20_000.0), (74.0, 0.0), (9_999.0, -1.0)]);
        let r = lock(&rates);
        assert_eq!(r.vehicle, Some((1, 1)));
        assert_eq!(r.ours, Some(253));
        let states: Vec<_> = r.rows.iter().map(|r| r.state).collect();
        assert_eq!(states, [RateState::Answered(0), RateState::Answered(0), RateState::Answered(2)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The first update `ok` takes, waiting for it (a slow CI machine takes its time), or a
    /// panic naming `what` after a while.
    fn until(updates: &std::sync::mpsc::Receiver<Update>, what: &str, ok: impl Fn(&Update) -> bool) -> Update {
        let end = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            match updates.recv_timeout(end.saturating_duration_since(std::time::Instant::now())) {
                Ok(u) if ok(&u) => return u,
                Ok(_) => {}
                Err(_) => panic!("no update with {what}"),
            }
        }
    }

    /// A TCP server that drops the link and takes it again: the session goes on in the
    /// same log, the cut is counted, and Clear and the window trim what the plots get.
    #[test]
    fn tcp_reconnects_and_the_window_trims() {
        let dialect = tlog::Dialect::bundled();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        let dir = std::env::temp_dir().join(format!("strake-tcp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let control = Arc::new(Control::default());
        let (stop2, control2, rec, source) =
            (stop.clone(), control.clone(), dir.join("t.tlog"), Source::Tcp(addr.to_string()));
        let (tx, updates) = std::sync::mpsc::channel();
        let h = std::thread::spawn(move || {
            // (as the UI does, taking each update)
            run(&source, &rec, dialect, &stop2, &Mutex::new(Rates::default()), &control2, |u| {
                tx.send(u).unwrap();
                control2.unread.store(false, Ordering::Relaxed);
            })
        });
        let hb = |seq: u8| {
            let mut p = 0u32.to_le_bytes().to_vec();
            p.extend([2, 3, 0, 4, 3]);
            tlog::encode(dialect, 0, 1, 1, seq, &p).unwrap()
        };
        let (mut a, _) = server.accept().unwrap();
        for k in 0..5 {
            a.write_all(&hb(k)).unwrap();
        }
        until(&updates, "the first 5 frames", |u| u.stats.frames == 5);
        drop(a);
        // It notices, and connects again.
        let (mut b, _) = server.accept().unwrap();
        for k in 5..10 {
            b.write_all(&hb(k)).unwrap();
        }
        let last = until(&updates, "10 frames", |u| u.stats.frames == 10);
        assert_eq!(last.stats.reconnects, 1);
        assert_eq!(last.log.messages["HEARTBEAT"].len(), 10, "one session");
        // Clear: the plots start afresh; what comes next is kept.
        control.clear.store(true, Ordering::Relaxed);
        // Clear empties the plots at once, with nothing new.
        until(&updates, "the plots cleared", |u| u.log.messages.is_empty());
        for k in 10..12 {
            b.write_all(&hb(k)).unwrap();
        }
        let last = until(&updates, "12 frames", |u| u.stats.frames == 12);
        stop.store(true, Ordering::Relaxed);
        assert_eq!(h.join().unwrap(), "stopped");
        assert_eq!(last.log.messages["HEARTBEAT"].len(), 2);
        assert_eq!(last.stats.frames, 12, "the counts (and the recording) keep everything");
        assert_eq!(tlog::parse_file(&dir.join("t.tlog"), dialect).unwrap().messages["HEARTBEAT"].len(), 12);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Frames sent over UDP decode to what the file holds, and the recording reads back
    /// as the same log.
    #[test]
    fn udp_loopback_matches_the_file() {
        let dialect = tlog::Dialect::bundled();
        // A small session: heartbeats and attitude from a copter.
        let mut file = Vec::new();
        let mut frames: Vec<Vec<u8>> = Vec::new();
        let t0 = 1_700_000_000_000_000u64;
        for i in 0..50u32 {
            let mut hb = 5u32.to_le_bytes().to_vec(); // custom_mode LOITER
            hb.extend([2, 3, 0, 4, 3]); // type quad, autopilot ArduPilot, base_mode, status, version
            let mut att = (i * 100).to_le_bytes().to_vec();
            for v in [0.01 * i as f32, -0.5, 1.0, 0.0, 0.0, 0.0] {
                att.extend(v.to_le_bytes());
            }
            for (id, p) in [(0u32, hb), (30u32, att)] {
                let f = tlog::encode(dialect, id, 1, 1, i as u8, &p).unwrap();
                file.extend((t0 + i as u64 * 20_000).to_be_bytes());
                file.extend(&f);
                frames.push(f);
            }
        }
        let want = tlog::parse(&file, dialect).unwrap();

        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = rx.local_addr().unwrap();
        drop(rx);
        let dir = std::env::temp_dir().join(format!("strake-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let recording = dir.join("rec.tlog");
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, rec2, source) = (stop.clone(), recording.clone(), Source::Udp(addr.to_string()));
        let (tx, updates) = std::sync::mpsc::channel();
        let h = std::thread::spawn(move || {
            let control = Control::default();
            run(&source, &rec2, dialect, &stop2, &Mutex::new(Rates::default()), &control, |u| {
                tx.send(u).unwrap();
                control.unread.store(false, Ordering::Relaxed);
            })
        });
        std::thread::sleep(Duration::from_millis(150));
        let out = UdpSocket::bind("127.0.0.1:0").unwrap();
        for f in &frames {
            out.send_to(f, addr).unwrap();
        }
        std::thread::sleep(Duration::from_millis(400));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(h.join().unwrap(), "stopped");
        let last = updates.try_iter().last().expect("an update");
        assert_eq!(last.stats.frames, 100);
        for name in ["HEARTBEAT", "ATTITUDE"] {
            assert_eq!(last.log.messages[name].len(), want.messages[name].len(), "{name}");
        }
        assert_eq!(last.log.messages["ATTITUDE"].num("roll"), want.messages["ATTITUDE"].num("roll"));
        assert_eq!(last.log.vehicle, logcore::VehicleType::Copter);
        assert!(last.log.utc_offset.is_some(), "receive times are wall-clock times");
        let reread = tlog::parse_file(&recording, dialect).unwrap();
        assert_eq!(reread.messages["ATTITUDE"].num("roll"), want.messages["ATTITUDE"].num("roll"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
