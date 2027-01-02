//! Live MAVLink: a log that fills as a vehicle (SITL, or one on the bench) sends telemetry.
//!
//! A thread owns the socket and a [`tlog::Decoder`]. Every frame received is written to a
//! recording (an ordinary .tlog), and every so often the thread makes a complete
//! [`Log`] of what has come so far, with its tracks, and hands it to the app, which swaps it
//! in under the same log id (`LoadedLog::replace`). Panes never see a log change under them.
//!
//! Strake listens. It sends only what the user starts: **Request rates…** sends COMMAND_LONG
//! MAV_CMD_SET_MESSAGE_INTERVAL, one per message asked for, and **Download logs…** (or
//! the Download new logs preference, on connecting) sends COMMAND_LONG
//! MAV_CMD_REQUEST_MESSAGE of AUTOPILOT_VERSION and MAV_CMD_DO_SEND_BANNER (they name the
//! vehicle's folder),
//! a PARAM_REQUEST_READ of LOG_BACKEND_TYPE, then FILE_TRANSFER_PROTOCOL (MAVLink FTP)
//! requests to list, read and delete ([`download`]), or for a board that logs to a flash
//! chip, LOG_REQUEST_* and LOG_ERASE ([`log_request`]). **Download parameters** reads them
//! over MAVLink FTP ([`download::params`]). Never HEARTBEAT, PARAM_SET,
//! RC_CHANNELS_OVERRIDE or MANUAL_CONTROL, the messages that make ArduPilot count a ground
//! station as present for its failsafes. `send_frame` is the only place that sends.
//! Strake isn't a ground station, so it doesn't use their ids (255/190 is MAVProxy's,
//! Mission Planner's and QGC's): see `our_sysid`.

use crate::state::{Bg, LogId};

pub mod download;
pub mod log_request;
mod logs_window;
mod rates;
pub mod ws;
use crate::util::Track;
use logcore::Log;
pub use logs_window::{
    auto_download, choose_download_dir, download_badge, download_dir, download_options, download_window, open_finished,
    DownloadDialog,
};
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
    /// A WebSocket server's address (`ws://localhost:56781`, Mission Planner's; `wss://…`).
    WebSocket(String),
}

/// The baud rate when none is given: ArduPilot's USB and telemetry radios' common rate
/// (USB ignores it).
pub const DEFAULT_BAUD: u32 = 115_200;

impl Source {
    /// `udp:14550`, `udp:0.0.0.0:14550`, `tcp:127.0.0.1:5760`, `tcp:5760` (localhost),
    /// `serial:/dev/ttyACM0`, `serial:COM3:57600` (the baud last; 115200 if left out),
    /// `ws://HOST:PORT/PATH`, `wss://…`.
    pub fn parse(s: &str) -> Result<Source, String> {
        let s = s.trim();
        if ws::is_url(s) {
            ws::check(s)?;
            return Ok(Source::WebSocket(s.to_string()));
        }
        let (kind, rest) = s
            .split_once(':')
            .ok_or("expected udp:PORT, udp:HOST:PORT, tcp:HOST:PORT, serial:DEVICE[:BAUD] or ws://HOST:PORT")?;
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
            let (host, port) = full.rsplit_once(':').ok_or("missing port")?;
            port.parse::<u16>().map_err(|_| format!("bad port \"{port}\""))?;
            if host.trim().is_empty() {
                return Err(format!("missing the host before the port ({kind}:HOST:{port}, or {kind}:{port})"));
            }
            Ok(full)
        };
        match kind.to_ascii_lowercase().as_str() {
            "udp" => Ok(Source::Udp(addr("0.0.0.0")?)),
            "tcp" => Ok(Source::Tcp(addr("127.0.0.1")?)),
            k => Err(format!("unknown kind \"{k}\": use udp, tcp, serial, ws:// or wss://")),
        }
    }

    /// As [`Source::parse`] reads it back.
    pub fn spec(&self) -> String {
        match self {
            Source::Udp(a) => format!("udp:{a}"),
            Source::Tcp(a) => format!("tcp:{a}"),
            Source::Serial(d, b) => format!("serial:{d}:{b}"),
            Source::WebSocket(u) => u.clone(),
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
            // Without a pairing token, which isn't shown or kept in the recording's name.
            Source::WebSocket(u) => ws::display(u),
        }
    }

    /// The certificates trusted for this source's host: none but a `wss://` link's.
    pub fn trust_key(&self) -> Option<String> {
        match self {
            Source::WebSocket(u) if u.to_ascii_lowercase().starts_with("wss://") => ws::host_port(u),
            _ => None,
        }
    }

    /// Whether a cut link is tried again (a TCP server restarting, a USB cable replugged);
    /// UDP just waits for the next datagram.
    fn reconnects(&self) -> bool {
        !matches!(self, Source::Udp(_))
    }
}

/// A serial port this computer has: its name (`COM5`, `/dev/ttyACM0`), and the device on
/// it when it says (a USB device's product, and maker).
#[derive(Clone, Debug, PartialEq)]
pub struct SerialPort {
    pub name: String,
    pub device: Option<String>,
}

impl SerialPort {
    /// As the Connect dialog lists it: `COM5 · CubeOrange (Hex/ProfiCNC)`.
    pub fn label(&self) -> String {
        match &self.device {
            Some(d) => format!("{} · {d}", self.name),
            None => self.name.clone(),
        }
    }
}

/// The serial ports this computer has, for the Connect dialog, by name.
pub fn serial_ports() -> Vec<SerialPort> {
    let mut v: Vec<SerialPort> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            let device = match p.port_type {
                serialport::SerialPortType::UsbPort(u) => usb_device(&p.port_name, u.product, u.manufacturer),
                _ => None,
            };
            SerialPort { name: p.port_name, device }
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// A USB device's description: its product, with its maker unless the product names it.
/// (Windows adds the port to the product: `CubeOrange (COM5)`; that is dropped.)
fn usb_device(port: &str, product: Option<String>, maker: Option<String>) -> Option<String> {
    let product =
        product.map(|p| p.trim_end_matches(&format!(" ({port})")).trim().to_string()).filter(|p| !p.is_empty());
    let maker = maker.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    match (product, maker) {
        (Some(p), Some(m)) if !p.to_lowercase().contains(&m.to_lowercase()) => Some(format!("{p} ({m})")),
        (Some(p), _) => Some(p),
        (None, m) => m,
    }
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
    /// Set while a cut link is being connected again: since when, and the last error. Set
    /// with [`set_reconnecting`](Self::set_reconnecting), which wakes the UI.
    pub reconnecting: Mutex<Option<(Instant, String)>>,
    /// The UI to wake when `reconnecting` changes (None in tests).
    pub ui: std::sync::OnceLock<egui::Context>,
    /// An update sent that the UI hasn't taken from the channel yet: no other is built
    /// meanwhile, so a busy UI (a file dialog open) doesn't pile up copies of the log.
    pub unread: AtomicBool,
    /// The certificates a `wss://` link trusts beyond the usual authorities, and the one it
    /// refused.
    pub cert: ws::Trust,
}

impl Control {
    /// Mark the link lost (with why) or back (None), and redraw the UI: the ● LIVE badge
    /// and Info say so, though no data comes to wake it.
    fn set_reconnecting(&self, r: Option<(Instant, String)>) {
        *self.reconnecting.lock().unwrap_or_else(|p| p.into_inner()) = r;
        if let Some(ctx) = self.ui.get() {
            ctx.request_repaint();
        }
    }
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
    /// The vehicle's logs, and downloads of them, shared with the thread.
    pub downloads: Arc<Mutex<download::Downloads>>,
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

    /// A link with no thread behind it, for tests of what the UI makes of its state.
    #[cfg(test)]
    pub fn idle() -> Link {
        Link {
            source: Source::Udp("0.0.0.0:14550".into()),
            recording: PathBuf::new(),
            stats: Stats::default(),
            ended: None,
            stop: Default::default(),
            rates: Default::default(),
            control: Default::default(),
            downloads: Default::default(),
        }
    }

    /// The link was cut, and is being connected again.
    pub fn reconnecting(&self) -> bool {
        self.control.reconnecting.lock().unwrap_or_else(|p| p.into_inner()).is_some()
    }

    /// Ask for every parameter of the vehicle, or stop a download of them.
    pub fn download_params(&self, go: bool) {
        download_lock(&self.downloads).params =
            if go { download::ParamsState::Wanted } else { download::ParamsState::Idle };
    }

    /// Where the parameters' download stands.
    pub fn params_state(&self) -> download::ParamsState {
        download_lock(&self.downloads).params.clone()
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

/// Snapshots are made at most ten times a second, and building them may take at most a
/// fifth of the time: as a session grows and each copy costs more, they come less often.
/// (The panes move smoothly between them: [`LiveClock`].)
pub(crate) fn next_delay(last_build: Duration) -> Duration {
    const FASTEST: Duration = Duration::from_millis(100);
    const SHARE: f64 = 0.2;
    FASTEST.max(last_build.div_f64(SHARE))
}

/// The time the panes show while following live data. Data comes in snapshots, a few a
/// second; shown as it comes, everything would move in steps. This clock instead runs at
/// real speed every frame, a little behind the newest data (about one snapshot's interval,
/// learned as they come), and is steered gently toward it: each sample is shown as the
/// clock reaches it, so the plots scroll and the cursor, map and HUD move smoothly.
#[derive(Debug, Default)]
pub struct LiveClock {
    /// The time shown (the plots' timeline), once started.
    shown: Option<f64>,
    /// The newest data, and when it came.
    newest: f64,
    at: Option<Instant>,
    /// Seconds between snapshots, smoothed.
    gap: f64,
    /// The last frame's wall time.
    last: Option<Instant>,
    moving: bool,
}

impl LiveClock {
    /// How far behind the newest data the clock runs: a snapshot's interval and a margin,
    /// so the next one comes before the clock reaches the end of the data.
    fn delay(&self) -> f64 {
        (self.gap * 1.25 + 0.05).clamp(0.1, 2.0)
    }

    /// Start again (following stopped, or a new session).
    pub fn reset(&mut self) {
        *self = LiveClock::default();
    }

    /// The time to show at wall time `now`, the newest data being at `newest`.
    pub fn tick(&mut self, newest: f64, now: Instant) -> f64 {
        match self.at {
            None => {
                self.gap = 0.1;
                self.newest = newest;
                self.at = Some(now);
            }
            Some(at) if newest > self.newest => {
                let gap = now.duration_since(at).as_secs_f64().clamp(0.02, 3.0);
                self.gap += (gap - self.gap) * 0.2;
                self.newest = newest;
                self.at = Some(now);
            }
            // Older data (a log cleared, a new session): start over from it.
            Some(_) if newest < self.newest - 1.0 => {
                self.reset();
                return self.tick(newest, now);
            }
            // A little older (an offset changed, one of two live logs gone): from there.
            Some(_) if newest < self.newest => {
                self.newest = newest;
                self.at = Some(now);
            }
            Some(_) => {}
        }
        let since = self.at.map_or(0.0, |a| now.duration_since(a).as_secs_f64());
        // Where the data has got to by now, as far as is known: the newest, and the time since
        // it came, but not much past when the next was due (a quiet link stops the clock).
        let target = self.newest + since.min(self.gap * 1.5 + 0.1) - self.delay();
        let dt = self.last.map_or(0.0, |l| now.duration_since(l).as_secs_f64()).clamp(0.0, 0.25);
        self.last = Some(now);
        let shown = match self.shown {
            Some(s) if (target - s).abs() < 2.0 => {
                // On at real speed, and a part of the way to the target: about a second to
                // take up a difference, so a late or early snapshot is never a jump.
                let s1 = s + dt;
                (s1 + (target - s1) * (dt / 1.0).min(1.0)).max(s)
            }
            // Far off (started, a gap in the data): there at once.
            _ => target,
        };
        let shown = shown.min(self.newest);
        // Moved, or with ground still to cover (a frame with no time between).
        self.moving = self.shown != Some(shown) || shown < target.min(self.newest) - 1e-9;
        self.shown = Some(shown);
        shown
    }

    /// The last tick moved the time on, or has further to go: a quiet link that has been
    /// caught up with doesn't need drawing again until new data comes (which asks for it).
    pub fn moving(&self) -> bool {
        self.moving
    }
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
    WebSocket(Box<ws::Ws>),
}

/// How long a read waits: short while rate requests are waiting to go (so each goes as
/// soon as the last is answered), longer otherwise.
const READ_WAIT: Duration = Duration::from_millis(100);
const READ_WAIT_BUSY: Duration = Duration::from_millis(10);

impl Conn {
    fn open(source: &Source, stop: &AtomicBool, trust: &ws::Trust) -> Result<Conn, String> {
        let timeout = Some(READ_WAIT);
        match source {
            Source::Udp(a) => {
                let s = UdpSocket::bind(resolve(a)?).map_err(|e| format!("can't listen on {a}: {e}"))?;
                s.set_read_timeout(timeout).map_err(|e| e.to_string())?;
                Ok(Conn::Udp(s))
            }
            Source::Tcp(a) => {
                let s = tcp_connect(a, stop)?;
                s.set_read_timeout(timeout).map_err(|e| e.to_string())?;
                Ok(Conn::Tcp(s))
            }
            Source::WebSocket(u) => ws::Ws::open(u, stop, trust, tcp_connect).map(|w| Conn::WebSocket(Box::new(w))),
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
            Conn::WebSocket(w) => {
                w.set_wait(d);
                Ok(())
            }
        };
    }

    /// Bytes received, and from where; Ok(None) when nothing came in the timeout.
    fn read(&mut self, buf: &mut [u8]) -> Result<Option<(usize, Option<SocketAddr>)>, ws::Cut> {
        let cut = |why: String| ws::Cut { why, retry: true };
        let r = match self {
            Conn::Udp(s) => s.recv_from(buf).map(|(n, a)| (n, Some(a))),
            Conn::WebSocket(w) => return w.read(buf).map(|r| r.map(|n| (n, w.peer()))),
            Conn::Tcp(s) => match s.read(buf) {
                Ok(0) => return Err(cut("the connection was closed".into())),
                r => r.map(|n| (n, s.peer_addr().ok())),
            },
            Conn::Serial(s, empty) => {
                let (t, wait) = (Instant::now(), s.timeout());
                match s.read(buf) {
                    Ok(0) if t.elapsed() < wait / 2 => {
                        *empty += 1;
                        if *empty >= 3 {
                            return Err(cut("the serial port was closed".into()));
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
            Err(e) => Err(cut(e.to_string())),
        }
    }
}

fn resolve(a: &str) -> Result<SocketAddr, String> {
    a.to_socket_addrs().map_err(|e| format!("{a}: {e}"))?.next().ok_or_else(|| format!("{a}: no address"))
}

/// Connect to a TCP server: tried for 5 s, in short attempts, so Stop is heard meanwhile.
/// Each address the name has is tried (`localhost` is both ::1 and 127.0.0.1, and a server
/// may listen on one only).
fn tcp_connect(a: &str, stop: &AtomicBool) -> Result<TcpStream, String> {
    let all: Vec<SocketAddr> = a.to_socket_addrs().map_err(|e| format!("{a}: {e}"))?.collect();
    if all.is_empty() {
        return Err(format!("{a}: no address"));
    }
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let mut last = None;
        for to in &all {
            match TcpStream::connect_timeout(to, Duration::from_millis(250)) {
                Ok(s) => return Ok(s),
                Err(e) => last = Some(e),
            }
        }
        let e = last.expect("an address tried");
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        if Instant::now() >= until {
            return Err(format!("can't connect to {a}: {e}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Start receiving from `source` for log `id`: updates and the end arrive on `tx`. A
/// `wss://` source also trusts the certificates `trusted` (self-signed ones the user chose).
pub fn start(
    source: Source,
    trusted: Vec<ws::Fingerprint>,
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
        control: Arc::new(Control { cert: ws::Trust::new(trusted), ..Default::default() }),
        downloads: Default::default(),
    };
    let rates = link.rates.clone();
    let control = link.control.clone();
    let _ = control.ui.set(ctx.clone());
    let downloads = link.downloads.clone();
    std::thread::Builder::new()
        .name(format!("live {}", source.name()))
        .spawn(move || {
            let reason = crate::util::guarded("The live connection", || {
                Ok::<_, String>(run(
                    &source,
                    &recording,
                    &dialect,
                    &stop,
                    Shared { rates: &rates, control: &control, downloads: &downloads },
                    |u| {
                        let _ = tx.send(Bg::Live(id, Box::new(u)));
                        ctx.request_repaint();
                    },
                ))
            })
            .unwrap_or_else(|e| e);
            let _ = tx.send(Bg::LiveEnded(id, reason));
            ctx.request_repaint();
        })
        .map_err(|e| e.to_string())?;
    Ok(link)
}

/// What the link's thread shares with the app: requests from it, and their progress.
struct Shared<'a> {
    rates: &'a Mutex<Rates>,
    control: &'a Control,
    downloads: &'a Mutex<download::Downloads>,
}

/// Receive until stopped or the link fails; returns why it ended.
fn run(
    source: &Source,
    recording: &std::path::Path,
    dialect: &tlog::Dialect,
    stop: &AtomicBool,
    shared: Shared,
    mut send: impl FnMut(Update),
) -> String {
    let Shared { rates, control, downloads } = shared;
    let mut conn = match Conn::open(source, stop, &control.cert) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let mut rec = match std::fs::File::create(recording) {
        Ok(f) => std::io::BufWriter::new(f),
        Err(e) => return format!("can't write the recording {}: {e}", recording.display()),
    };
    let mut dec = tlog::Decoder::new();
    // A log being downloaded arrives as FTP packets: the downloader writes it to its file,
    // and neither the plots nor the recording keep a second copy (the recording keeps FTP
    // between others on the link; the plots have no use for any).
    dec.pass(download::FILE_TRANSFER_PROTOCOL);
    dec.pass(log_request::LOG_DATA);
    let mut engine = download::Downloader::default();
    let mut armed = false;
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
    // The defaults of the parameters downloaded: telemetry has no message for them.
    let mut defaults: std::collections::HashMap<String, f64> = Default::default();
    let now_us =
        || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as i64);
    let snapshot = |dec: &mut tlog::Decoder,
                    stats: &mut Stats,
                    rec: &mut std::io::BufWriter<std::fs::File>,
                    rec_err: &mut Option<String>,
                    defaults: &std::collections::HashMap<String, f64>| {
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
        for (name, d) in defaults {
            if let Some(p) = log.params.get_mut(name) {
                p.default = Some(*d);
            }
        }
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
                let rx = Instant::now();
                dec.push_bytes(&buf[..n], now_us, dialect, |frame| {
                    let parts = tlog::frame_parts(frame);
                    let to_us = parts
                        .filter(|(id, ..)| *id == download::FILE_TRANSFER_PROTOCOL)
                        .and_then(|(.., p)| download::addressed_to(p, (ours?, OUR_COMP)));
                    let from_vehicle = parts.is_some_and(|(_, s, c, _)| dec_primary == Some((s, c)));
                    // A download's data (FTP to us, or LOG_DATA of the log being fetched) is in its
                    // file, not the recording too.
                    let claimed = from_vehicle && parts.is_some_and(|(id, _, _, p)| engine.claims(id, p));
                    if rec_err.is_none() && to_us.is_none() && !claimed {
                        if let Err(e) = rec.write_all(&stamp).and_then(|_| rec.write_all(frame)) {
                            rec_err = Some(e.to_string());
                            stats.rec_err = rec_err.clone();
                        }
                    }
                    if let Some((id, sys, comp, p)) = parts {
                        heard[sys as usize] = true;
                        if id == 0 {
                            peers.insert((sys, comp), peer);
                        }
                        if dec_primary == Some((sys, comp)) {
                            // HEARTBEAT's base_mode (byte 6): armed is its top bit.
                            if id == 0 {
                                armed = p.get(6).is_some_and(|b| b & 128 != 0);
                            }
                        }
                    }
                    if let (Some((id, _, _, p)), true) = (parts, from_vehicle) {
                        engine.on_frame(id, p, to_us.as_ref(), rx);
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
            Err(c) if !source.reconnects() || !c.retry => break c.why,
            Err(ws::Cut { why: e, .. }) => {
                // A cut TCP link or serial port: what came stays, and the same session goes
                // on once it is back (the server restarted, the cable was replugged).
                let cut = Instant::now();
                control.set_reconnecting(Some((Instant::now(), e)));
                if let Some(u) =
                    snapshot(&mut dec, &mut stats, &mut rec, &mut rec_err, &defaults).filter(|_| stats.frames > snapped)
                {
                    send(u);
                    snapped = stats.frames;
                }
                dec.drop_partial();
                let back = loop {
                    if stop.load(Ordering::Relaxed) {
                        break Err("stopped".to_string());
                    }
                    let tried = Instant::now();
                    match Conn::open(source, stop, &control.cert) {
                        Ok(c) => break Ok(c),
                        // Another certificate than the one trusted (a bridge restarted with a
                        // new self-signed one): trying again won't change it. The session
                        // ends, and the app offers to trust it.
                        Err(e) if control.cert.refused().is_some() => break Err(e),
                        Err(e) => {
                            control.set_reconnecting(Some((Instant::now(), e)));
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
                control.set_reconnecting(None);
                match back {
                    Ok(c) => {
                        conn = c;
                        wait = READ_WAIT;
                        stats.reconnects += 1;
                        engine.reconnected(cut, Instant::now());
                    }
                    Err(why) => break why,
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
        // Log downloads: their requests, to the vehicle.
        if let Some(target) = dec.primary() {
            let reqs = {
                let mut d = download_lock(downloads);
                d.armed = armed;
                let r = engine.step(&mut d, target, Instant::now());
                busy |= d.busy() || d.params.active();
                r
            };
            // The parameters, all come: into the log and the recording as PARAM_VALUEs, as
            // MAVProxy records those it fetches this way.
            if let Some(got) = engine.take_params() {
                let ts = now_us();
                let n = got.len();
                for (i, p) in got.into_iter().enumerate() {
                    let payload = p.param_value(i, n);
                    let Some(f) =
                        tlog::encode(dialect, log_request::PARAM_VALUE, target.0, tlog::FETCHED_BY, i as u8, &payload)
                    else {
                        break;
                    };
                    dec.push_frame(&f, ts, dialect);
                    if rec_err.is_none() {
                        if let Err(e) = rec.write_all(&(ts as u64).to_be_bytes()).and_then(|_| rec.write_all(&f)) {
                            rec_err = Some(e.to_string());
                            stats.rec_err = rec_err.clone();
                        }
                    }
                    if let Some(d) = p.default {
                        defaults.insert(p.name, d);
                    }
                }
                // (shown with the next snapshot, whatever else comes)
                snapped = 0;
            }
            // Files written with the window free to read the downloads meanwhile.
            let ended = engine.disk();
            if !ended.is_empty() {
                download_lock(downloads).ended(ended);
            }
            if !reqs.is_empty() {
                let to = peers.get(&target).copied().flatten();
                let sys = *ours.get_or_insert_with(|| our_sysid(&heard));
                lock(rates).ours = Some(sys);
                for (msgid, payload) in reqs {
                    seq = seq.wrapping_add(1);
                    let sent = tlog::encode(dialect, msgid, sys, OUR_COMP, seq, &payload)
                        .ok_or_else(|| format!("the MAVLink definitions have no message {msgid}"))
                        .map(|f| send_frame(&mut conn, to, &f));
                    // A cut link that is connected again: the next read finds it cut, and the
                    // downloads go on once it is back. A lost request is asked again.
                    if source.reconnects() && matches!(sent, Ok(Err(_))) {
                        break;
                    }
                    if let Err(e) = sent.flatten() {
                        engine.stop(&mut download_lock(downloads), &format!("couldn't send to the vehicle: {e}"));
                        engine.disk();
                        break;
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
            if let Some(u) = snapshot(&mut dec, &mut stats, &mut rec, &mut rec_err, &defaults) {
                control.unread.store(true, Ordering::Relaxed);
                send(u);
            }
            snapped = stats.frames;
            next_snapshot = Instant::now() + next_delay(t.elapsed());
        }
    };
    engine.stop(&mut download_lock(downloads), &format!("the connection ended: {reason}"));
    engine.disk();
    if let Some(u) =
        snapshot(&mut dec, &mut stats, &mut rec, &mut rec_err, &defaults).filter(|_| stats.frames > snapped)
    {
        send(u);
    }
    flush_recording(&mut rec, &mut rec_err, &mut stats);
    // Nothing came: no empty recording is left (closed first, as Windows needs).
    drop(rec);
    if stats.frames == 0 {
        let _ = std::fs::remove_file(recording);
    }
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

/// The downloads, even if a thread holding them panicked.
pub(crate) fn download_lock(d: &Mutex<download::Downloads>) -> std::sync::MutexGuard<'_, download::Downloads> {
    d.lock().unwrap_or_else(|e| e.into_inner())
}

/// The rate requests, even if a thread holding them panicked.
pub(crate) fn lock(rates: &Mutex<Rates>) -> std::sync::MutexGuard<'_, Rates> {
    rates.lock().unwrap_or_else(|e| e.into_inner())
}

/// Send one MAV_CMD_SET_MESSAGE_INTERVAL.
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
    send_frame(conn, to, &frame)
}

/// Send a frame to the vehicle (over UDP, to where its heartbeats come from): the only
/// place Strake sends anything.
fn send_frame(conn: &mut Conn, to: Option<SocketAddr>, frame: &[u8]) -> Result<(), String> {
    match conn {
        Conn::Udp(s) => {
            let to = to.ok_or("no address to send to")?;
            s.send_to(frame, to).map(|_| ()).map_err(|e| e.to_string())
        }
        Conn::Tcp(s) => s.write_all(frame).map_err(|e| e.to_string()),
        Conn::Serial(s, _) => s.write_all(frame).map_err(|e| e.to_string()),
        Conn::WebSocket(w) => w.send(frame),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A USB port is named for its device: the product, its maker when the product doesn't
    /// name it, and without the port Windows adds.
    #[test]
    fn usb_ports_named_for_their_device() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(
            usb_device("COM5", s("CubeOrange (COM5)"), s("Hex/ProfiCNC")).as_deref(),
            Some("CubeOrange (Hex/ProfiCNC)")
        );
        assert_eq!(
            usb_device("/dev/ttyACM0", s("ArduPilot MatekH743"), s("ArduPilot")).as_deref(),
            Some("ArduPilot MatekH743")
        );
        assert_eq!(usb_device("COM3", None, s("FTDI")).as_deref(), Some("FTDI"));
        assert_eq!(usb_device("COM3", s(" "), None), None);
        let p = SerialPort { name: "COM5".into(), device: s("CubeOrange") };
        assert_eq!(p.label(), "COM5 · CubeOrange");
    }

    #[test]
    fn sources_parse() {
        assert_eq!(Source::parse("udp:14550"), Ok(Source::Udp("0.0.0.0:14550".into())));
        let ws = Source::parse(" wss://10.0.0.2:56781/?token=abc ").unwrap();
        assert_eq!(ws, Source::WebSocket("wss://10.0.0.2:56781/?token=abc".into()));
        assert_eq!(ws.name(), "wss://10.0.0.2:56781", "no token in the name");
        assert_eq!(ws.trust_key().as_deref(), Some("10.0.0.2:56781"));
        assert_eq!(Source::parse(&ws.spec()), Ok(ws));
        assert_eq!(Source::parse("ws://localhost:56781").unwrap().trust_key(), None);
        assert!(Source::parse("ws://").is_err());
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
        assert!(Source::parse("udp::14550").is_err_and(|e| e.contains("host")));
        assert!(Source::parse("tcp: :5760").is_err());
        assert_eq!(Source::parse("tcp:[::1]:5760"), Ok(Source::Tcp("[::1]:5760".into())));
        assert!(Source::parse("14550").is_err());
        assert_eq!(Source::parse("udp:14550").unwrap().name(), "udp:14550");
        let s = Source::Tcp("127.0.0.1:5760".into());
        assert_eq!(Source::parse(&s.spec()), Ok(s));
    }

    #[test]
    fn snapshots_slow_down_as_they_take_longer() {
        assert_eq!(next_delay(Duration::from_millis(5)), Duration::from_millis(100));
        assert_eq!(next_delay(Duration::from_millis(20)), Duration::from_millis(100));
        assert_eq!(next_delay(Duration::from_millis(40)), Duration::from_millis(200));
        assert_eq!(next_delay(Duration::from_millis(100)), Duration::from_millis(500));
    }

    /// Snapshots five times a second, a little early or late: the clock moves on every
    /// frame by about the frame's time, never back, and stays a little behind the data.
    #[test]
    fn the_live_clock_runs_smoothly_between_snapshots() {
        let t0 = Instant::now();
        let mut c = LiveClock::default();
        let mut newest = 10.0;
        let mut next = 0.0;
        let mut last: Option<f64> = None;
        let jitter = [0.0, 0.03, -0.02, 0.05, -0.04, 0.01];
        for frame in 0..600 {
            let wall = frame as f64 / 60.0;
            if wall >= next {
                // The data up to the snapshot's time (the vehicle's clock runs with the wall's).
                newest = 10.0 + wall;
                next += 0.2 + jitter[frame % jitter.len()];
            }
            let s = c.tick(newest, t0 + Duration::from_secs_f64(wall));
            if let Some(l) = last {
                let step = s - l;
                if frame > 120 {
                    assert!((0.0..0.03).contains(&step), "frame {frame}: a step of {step}");
                }
            }
            assert!(s <= newest);
            if frame > 120 {
                assert!(c.moving(), "frame {frame}: drawn again while data comes");
            }
            last = Some(s);
        }
        let behind = newest - last.unwrap();
        assert!((0.05..0.5).contains(&behind), "{behind} behind the data");
    }

    /// The data stops (a quiet link): the clock stops soon after, at the newest data; a
    /// new session's data (older times) starts it again.
    #[test]
    fn the_live_clock_stops_when_the_data_does() {
        let t0 = Instant::now();
        let mut c = LiveClock::default();
        for k in 0..30 {
            c.tick(100.0 + k as f64 * 0.2, t0 + Duration::from_secs_f64(k as f64 * 0.2));
        }
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let mut s = 0.0;
        for k in 0..300 {
            s = c.tick(105.8, at(5.8 + k as f64 / 60.0));
        }
        assert!(s <= 105.8 && s > 105.4, "stopped near the newest data: {s}");
        assert!(!c.moving(), "nothing to draw again while it waits");
        // A little older data (an offset changed): the clock goes no further than it.
        let s2 = c.tick(105.5, at(11.0));
        assert!(s2 <= 105.5, "not past the newest data: {s2}");
        let s = c.tick(3.0, at(11.0));
        assert!(s < 3.0 && s > 2.0, "started again: {s}");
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

    /// Over a real UDP link: the log folder is listed and a log comes down exactly over
    /// MAVLink FTP, written to its file and kept out of the recording, as system 254 /
    /// component 155 and nothing but FTP requests (no heartbeat), after one PARAM_REQUEST_READ
    /// of LOG_BACKEND_TYPE (File: the logs are files), with every 13th reply lost on the way.
    #[test]
    fn logs_download_over_the_link() {
        use download::{sim::Server, Job, Status};
        let dialect = tlog::Dialect::bundled();
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let dir = std::env::temp_dir().join(format!("strake-download-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let downloads = Arc::new(Mutex::new(download::Downloads { want_list: true, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, dl2, rec, source) =
            (stop.clone(), downloads.clone(), dir.join("r.tlog"), Source::Udp(addr.to_string()));
        let h = std::thread::spawn(move || {
            let control = Control::default();
            let rates = Mutex::new(Rates::default());
            run(&source, &rec, dialect, &stop2, Shared { rates: &rates, control: &control, downloads: &dl2 }, |_| {
                control.unread.store(false, Ordering::Relaxed)
            })
        });
        listening(&dir.join("r.tlog"));

        let log: Vec<u8> = (0..60_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let mut server = Server::new("/APM/LOGS", vec![("00000001.BIN".into(), log.clone(), 1_766_000_000)]);
        server.rate = 2000.0;
        server.lose_every = 13;
        let vehicle = UdpSocket::bind("127.0.0.1:0").unwrap();
        vehicle.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        let mut vseq = 0u8;
        let mut send = |id: u32, p: &[u8]| {
            vseq = vseq.wrapping_add(1);
            vehicle.send_to(&tlog::encode(dialect, id, 1, 1, vseq, p).unwrap(), addr).unwrap();
        };
        let hb = {
            let mut p = 0u32.to_le_bytes().to_vec();
            p.extend([2, 3, 0, 4, 3]);
            p
        };
        let (mut seen, mut last_hb) = (Vec::new(), Instant::now() - Duration::from_secs(1));
        let mut from: Option<(u8, u8)> = None;
        let mut buf = [0u8; 300];
        let until = Instant::now() + Duration::from_secs(30);
        let done = loop {
            if Instant::now() > until {
                break None;
            }
            if last_hb.elapsed() > Duration::from_millis(200) {
                send(0, &hb);
                last_hb = Instant::now();
            }
            {
                let mut d = download_lock(&downloads);
                if let Some(e) = d.entries.clone().filter(|_| d.jobs.is_empty()) {
                    assert_eq!(e.len(), 1);
                    assert_eq!((e[0].id, e[0].time_utc, e[0].size), (1, 1_766_000_000, log.len() as u32));
                    d.jobs.push(Job::new(e[0].clone(), dir.join("got.bin")));
                }
                if let Some(Status::Done(p)) = d.jobs.first().map(|j| j.status.clone()) {
                    break Some(p);
                }
                if let Some(Status::Failed(e)) = d.jobs.first().map(|j| j.status.clone()) {
                    panic!("{e}");
                }
            }
            // Requests in.
            while let Ok((n, _)) = vehicle.recv_from(&mut buf) {
                let (id, sys, comp, p) = tlog::frame_parts(&buf[..n]).unwrap();
                assert_eq!((sys, comp), (254, 155), "an id no one on the link uses");
                seen.push(id);
                if id == 20 {
                    assert_eq!(&p[2..4], &[1, 1], "to the vehicle");
                    assert_eq!(&p[4..20], b"LOG_BACKEND_TYPE");
                    send(log_request::PARAM_VALUE, &param_value("LOG_BACKEND_TYPE", 1.0));
                }
                if id == download::FILE_TRANSFER_PROTOCOL {
                    assert_eq!(&p[1..3], &[1, 1], "to the vehicle");
                    from = Some((sys, comp));
                    server.handle(&download::Packet::decode(&p[3..]));
                }
            }
            // Replies out, to whoever asked.
            for r in server.tick() {
                let (sys, comp) = from.expect("asked");
                let mut p = vec![0, sys, comp];
                p.extend(r.encode());
                send(download::FILE_TRANSFER_PROTOCOL, &p);
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        std::thread::sleep(Duration::from_millis(100));
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        let p = done.expect("downloaded in time");
        assert!(std::fs::read(&p).unwrap() == log, "exact");
        assert_eq!(seen[0], 20, "LOG_BACKEND_TYPE asked for: {seen:?}");
        assert!(seen[1..].iter().all(|&id| id == download::FILE_TRANSFER_PROTOCOL), "then FTP only: {seen:?}");
        // The recording holds the heartbeats, not the log's data.
        let rec = tlog::parse(&std::fs::read(dir.join("r.tlog")).unwrap(), dialect).unwrap();
        assert!(rec.messages.values().any(|t| t.name == "HEARTBEAT"));
        assert!(rec.messages.values().all(|t| t.name != "FILE_TRANSFER_PROTOCOL"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Download new logs on connecting, over a real UDP link from a fresh connection (no
    /// listing asked for by the dialog): the board is asked for (AUTOPILOT_VERSION, then
    /// the banner), the logs listed twice, and the one the folder lacks comes down into
    /// the vehicle's folder, `Copter/<board>-<firmware>-<code>`.
    #[test]
    fn new_logs_download_on_connecting_over_the_link() {
        use download::{sim::Server, Status};
        let dialect = tlog::Dialect::bundled();
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let dir = std::env::temp_dir().join(format!("strake-auto-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut st = crate::state::AppState::new(egui::Context::default(), crate::state::Settings::default());
        st.settings.auto_download = true;
        st.settings.download_dir = Some(dir.join("logs"));
        let mut link = Link::idle();
        let downloads = link.downloads.clone();
        link.recording = dir.join("r.tlog");
        let mut l = crate::state::LoadedLog::new(logcore::Log::new(logcore::LogFormat::Tlog), 7);
        l.live = Some(link);
        st.logs.push(l);
        let ctx = egui::Context::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, dl2, rec, source) =
            (stop.clone(), downloads.clone(), dir.join("r.tlog"), Source::Udp(addr.to_string()));
        let h = std::thread::spawn(move || {
            let control = Control::default();
            let rates = Mutex::new(Rates::default());
            run(&source, &rec, dialect, &stop2, Shared { rates: &rates, control: &control, downloads: &dl2 }, |_| {
                control.unread.store(false, Ordering::Relaxed)
            })
        });
        listening(&dir.join("r.tlog"));

        let log: Vec<u8> = (0..20_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let mut server = Server::new("/APM/LOGS", vec![("00000001.BIN".into(), log.clone(), 1_766_000_000)]);
        server.rate = 5000.0;
        let vehicle = UdpSocket::bind("127.0.0.1:0").unwrap();
        vehicle.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        let mut vseq = 0u8;
        let mut send = |id: u32, p: &[u8]| {
            vseq = vseq.wrapping_add(1);
            vehicle.send_to(&tlog::encode(dialect, id, 1, 1, vseq, p).unwrap(), addr).unwrap();
        };
        let hb = {
            let mut p = 0u32.to_le_bytes().to_vec();
            p.extend([2, 3, 0, 4, 3]);
            p
        };
        // AUTOPILOT_VERSION: 4.7.3 official, APJ board 140, a 12-byte uid2.
        let uid2 = [0x10, 0, 0x20, 0, 1, 2, 3, 4, 5, 6, 7, 0];
        let version = {
            let mut p = vec![0u8; 78];
            p[16..20].copy_from_slice(&0x0407_03FFu32.to_le_bytes());
            p[28..32].copy_from_slice(&(140u32 << 16).to_le_bytes());
            p[60..72].copy_from_slice(&uid2);
            p
        };
        let text = |s: &str| {
            let mut p = vec![6u8];
            let mut t = s.as_bytes().to_vec();
            t.resize(50, 0);
            p.extend(t);
            p.extend([0, 0, 0]);
            p
        };
        let (mut commands, mut last_hb) = (Vec::new(), Instant::now() - Duration::from_secs(1));
        let mut from: Option<(u8, u8)> = None;
        let mut buf = [0u8; 300];
        let until = Instant::now() + Duration::from_secs(30);
        let done = loop {
            assert!(Instant::now() < until, "downloaded in time");
            if last_hb.elapsed() > Duration::from_millis(200) {
                send(0, &hb);
                last_hb = Instant::now();
            }
            crate::live::auto_download(&mut st, &ctx);
            if let Some(j) = download_lock(&downloads).jobs.first() {
                match &j.status {
                    Status::Done(p) => break p.clone(),
                    Status::Failed(e) => panic!("{e}"),
                    _ => {}
                }
            }
            while let Ok((n, _)) = vehicle.recv_from(&mut buf) {
                let (id, sys, comp, p) = tlog::frame_parts(&buf[..n]).unwrap();
                match id {
                    20 => send(log_request::PARAM_VALUE, &param_value("LOG_BACKEND_TYPE", 1.0)),
                    76 => {
                        let cmd = u16::from_le_bytes([p[28], p[29]]);
                        commands.push(cmd);
                        if cmd == 512 {
                            send(download::AUTOPILOT_VERSION, &version);
                        } else if cmd == 42428 {
                            send(download::STATUSTEXT, &text("ArduCopter V4.7.3 (abc1234)"));
                            send(download::STATUSTEXT, &text("CubeOrangePlus-bdshot 00200010 04030201 00070605"));
                        }
                    }
                    download::FILE_TRANSFER_PROTOCOL => {
                        from = Some((sys, comp));
                        server.handle(&download::Packet::decode(&p[3..]));
                    }
                    _ => {}
                }
            }
            for r in server.tick() {
                let (sys, comp) = from.expect("asked");
                let mut p = vec![0, sys, comp];
                p.extend(r.encode());
                send(download::FILE_TRANSFER_PROTOCOL, &p);
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        assert_eq!(commands, [512, 42428], "AUTOPILOT_VERSION, then the banner, once each");
        let board = download_lock(&downloads).board.clone().expect("the board");
        let folder = dir.join("logs").join("Copter").join(format!("CubeOrangePlus-bdshot-4.7.3-{}", board.hash()));
        assert_eq!(done.parent(), Some(folder.as_path()));
        assert!(std::fs::read(&done).unwrap() == log, "exact");
        assert!(download_lock(&downloads).jobs[0].auto);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A PARAM_VALUE payload, as ArduPilot sends one (an INT8 parameter).
    fn param_value(name: &str, v: f32) -> Vec<u8> {
        let mut p = v.to_le_bytes().to_vec();
        p.extend(1u16.to_le_bytes());
        p.extend(0u16.to_le_bytes());
        let mut n = name.as_bytes().to_vec();
        n.resize(16, 0);
        p.extend(n);
        p.push(2);
        p
    }

    /// A board that logs in raw blocks to a flash chip (LOG_BACKEND_TYPE Block): its logs are
    /// listed and downloaded exactly by LOG_REQUEST, over a link that loses some of the
    /// vehicle's messages. Strake sends only PARAM_REQUEST_READ and LOG_REQUEST messages
    /// (no FTP, no heartbeat, nothing erased), and the recording holds no LOG_DATA.
    #[test]
    fn block_logs_download_over_the_link() {
        use download::{Job, Status};
        let dialect = tlog::Dialect::bundled();
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let dir = std::env::temp_dir().join(format!("strake-block-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let downloads = Arc::new(Mutex::new(download::Downloads { want_list: true, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, dl2, rec, source) =
            (stop.clone(), downloads.clone(), dir.join("r.tlog"), Source::Udp(addr.to_string()));
        let h = std::thread::spawn(move || {
            let control = Control::default();
            let rates = Mutex::new(Rates::default());
            run(&source, &rec, dialect, &stop2, Shared { rates: &rates, control: &control, downloads: &dl2 }, |_| {
                control.unread.store(false, Ordering::Relaxed)
            })
        });
        listening(&dir.join("r.tlog"));
        let log: Vec<u8> = (0..40_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let mut v = log_request::sim::Vehicle::new(vec![vec![7; 500], log.clone()]);
        v.loss = 0.05;
        let vehicle = UdpSocket::bind("127.0.0.1:0").unwrap();
        vehicle.set_read_timeout(Some(Duration::from_millis(2))).unwrap();
        let mut vseq = 0u8;
        let mut send = |id: u32, p: &[u8]| {
            vseq = vseq.wrapping_add(1);
            vehicle.send_to(&tlog::encode(dialect, id, 1, 1, vseq, p).unwrap(), addr).unwrap();
        };
        let hb = {
            let mut p = 0u32.to_le_bytes().to_vec();
            p.extend([2, 3, 0, 4, 3]);
            p
        };
        let (mut seen, mut last_hb) = (Vec::new(), Instant::now() - Duration::from_secs(1));
        let mut buf = [0u8; 300];
        let until = Instant::now() + Duration::from_secs(60);
        let done = loop {
            if Instant::now() > until {
                break None;
            }
            if last_hb.elapsed() > Duration::from_millis(200) {
                send(0, &hb);
                last_hb = Instant::now();
            }
            {
                let mut d = download_lock(&downloads);
                if let Some(e) = d.entries.clone().filter(|_| d.jobs.is_empty()) {
                    assert_eq!(d.via, Some(download::Via::LogRequest));
                    assert_eq!(e.iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2]);
                    d.jobs.push(Job::new(e[1].clone(), dir.join("got.bin")));
                }
                match d.jobs.first().map(|j| j.status.clone()) {
                    Some(Status::Done(p)) => break Some(p),
                    Some(Status::Failed(e)) => panic!("{e}"),
                    _ => {}
                }
            }
            while let Ok((n, _)) = vehicle.recv_from(&mut buf) {
                let (id, sys, comp, p) = tlog::frame_parts(&buf[..n]).unwrap();
                assert_eq!((sys, comp), (254, 155));
                seen.push(id);
                let at = |i: usize| p.get(i).copied().unwrap_or(0);
                let u16_at = |i: usize| u16::from_le_bytes([at(i), at(i + 1)]);
                let u32_at = |i: usize| u32::from_le_bytes([at(i), at(i + 1), at(i + 2), at(i + 3)]);
                let m = match id {
                    20 => {
                        send(log_request::PARAM_VALUE, &param_value("LOG_BACKEND_TYPE", 4.0));
                        continue;
                    }
                    117 => log_request::Msg::List(u16_at(0), u16_at(2)),
                    119 => log_request::Msg::Data { id: u16_at(8), ofs: u32_at(0), count: u32_at(4) },
                    122 => log_request::Msg::End,
                    other => panic!("sent message {other}"),
                };
                v.hear(m);
            }
            for (id, p) in v.tick() {
                send(id, &p);
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        std::thread::sleep(Duration::from_millis(200));
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        let p = done.expect("downloaded in time");
        assert!(std::fs::read(&p).unwrap() == log, "exact");
        assert_eq!(seen[0], 20);
        assert!(seen.contains(&122), "LOG_REQUEST_END once done: {seen:?}");
        let rec = tlog::parse(&std::fs::read(dir.join("r.tlog")).unwrap(), dialect).unwrap();
        assert!(rec.messages.values().any(|t| t.name == "HEARTBEAT"));
        assert!(rec.messages.values().all(|t| t.name != "LOG_DATA"), "the log's data is in its file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every parameter over a real UDP link: in the log with its default, and in the recording.
    #[test]
    fn parameters_download_over_the_link() {
        use download::{sim::Server, ParamsState};
        let dialect = tlog::Dialect::bundled();
        let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let dir = std::env::temp_dir().join(format!("strake-params-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let downloads = Arc::new(Mutex::new(download::Downloads { params: ParamsState::Wanted, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, dl2, rec) = (stop.clone(), downloads.clone(), dir.join("r.tlog"));
        let (tx, updates) = std::sync::mpsc::channel();
        let h = std::thread::spawn(move || {
            let control = Control::default();
            let rates = Mutex::new(Rates::default());
            let shared = Shared { rates: &rates, control: &control, downloads: &dl2 };
            run(&Source::Udp(addr.to_string()), &rec, dialect, &stop2, shared, |u| {
                control.unread.store(false, Ordering::Relaxed);
                let _ = tx.send(u);
            })
        });
        listening(&dir.join("r.tlog"));
        let names: Vec<String> = (0..300).map(|i| format!("TEST{i:03}_GAIN")).collect();
        let list: Vec<(&str, u8, f64, f64)> =
            names.iter().enumerate().map(|(i, n)| (n.as_str(), 4, i as f64 * 0.5, 1.0)).collect();
        let file = download::params::pack(&list);
        let mut server = Server::new("@PARAM", vec![("param.pck?withdefaults=1".into(), file, 0)]);
        server.lose_every = 7;
        let vehicle = UdpSocket::bind("127.0.0.1:0").unwrap();
        vehicle.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        let mut vseq = 0u8;
        let mut send = |id: u32, p: &[u8]| {
            vseq = vseq.wrapping_add(1);
            vehicle.send_to(&tlog::encode(dialect, id, 1, 1, vseq, p).unwrap(), addr).unwrap();
        };
        let (mut last_hb, mut buf) = (Instant::now() - Duration::from_secs(1), [0u8; 300]);
        let (mut from, end) = ((0, 0), Instant::now() + Duration::from_secs(30));
        let got = loop {
            assert!(Instant::now() < end, "in time: {:?}", download_lock(&downloads).params);
            if last_hb.elapsed() > Duration::from_millis(200) {
                // custom_mode, type, autopilot, base_mode, system_status, mavlink_version
                send(0, &[0, 0, 0, 0, 2, 3, 0, 4, 3]);
                last_hb = Instant::now();
            }
            while let Ok((n, _)) = vehicle.recv_from(&mut buf) {
                let (id, sys, comp, p) = tlog::frame_parts(&buf[..n]).unwrap();
                assert_eq!(id, download::FILE_TRANSFER_PROTOCOL, "FTP only");
                from = (sys, comp);
                server.handle(&download::Packet::decode(&p[3..]));
            }
            for r in server.tick() {
                let mut p = vec![0, from.0, from.1];
                p.extend(r.encode());
                send(download::FILE_TRANSFER_PROTOCOL, &p);
            }
            if let Some(u) = updates.try_iter().find(|u| !u.log.params.is_empty()) {
                break u.log;
            }
        };
        assert_eq!(download_lock(&downloads).params, ParamsState::Done);
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        let rec = tlog::parse(&std::fs::read(dir.join("r.tlog")).unwrap(), dialect).unwrap();
        for log in [&*got, &rec] {
            assert_eq!(log.params.len(), 300);
            assert!(log
                .params
                .values()
                .zip(&list)
                .all(|(p, l)| p.name == l.0 && p.value == l.2 && p.history.len() == 1));
        }
        assert!(got.params.values().all(|p| p.default == Some(1.0)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every parameter of a real ArduPilot: SITL at `STRAKE_SITL_TCP`. Written, with defaults,
    /// to `STRAKE_SITL_PARAMS` (`NAME,value,default`) to compare with another tool's. Run by hand:
    /// `STRAKE_SITL_TCP=127.0.0.1:5760 STRAKE_SITL_PARAMS=… cargo test -p strake sitl_params -- --ignored`.
    #[test]
    #[ignore = "needs a running SITL"]
    fn sitl_params_download() {
        use download::ParamsState;
        let (Ok(addr), Ok(out)) = (std::env::var("STRAKE_SITL_TCP"), std::env::var("STRAKE_SITL_PARAMS")) else {
            panic!("set STRAKE_SITL_TCP and STRAKE_SITL_PARAMS");
        };
        let dialect = tlog::Dialect::bundled();
        let rec = PathBuf::from(format!("{out}.tlog"));
        let downloads = Mutex::new(download::Downloads { params: ParamsState::Wanted, ..Default::default() });
        let (stop, control, rates) = (AtomicBool::new(false), Control::default(), Mutex::new(Rates::default()));
        let (start, mut text) = (Instant::now(), String::new());
        let shared = Shared { rates: &rates, control: &control, downloads: &downloads };
        run(&Source::Tcp(addr), &rec, dialect, &stop, shared, |u| {
            control.unread.store(false, Ordering::Relaxed);
            let done = download_lock(&downloads).params == ParamsState::Done && !u.log.params.is_empty();
            if done && text.is_empty() {
                println!("{} parameters in {:.1} s", u.log.params.len(), start.elapsed().as_secs_f64());
                for p in u.log.params.values() {
                    text += &format!("{},{},{}\n", p.name, p.value, p.default.map_or("none".into(), |d| d.to_string()));
                }
            }
            if done || start.elapsed() > Duration::from_secs(60) {
                stop.store(true, Ordering::Relaxed);
            }
        });
        assert!(!text.is_empty(), "{:?}", download_lock(&downloads).params);
        std::fs::write(out, text).unwrap();
    }

    /// Against a real ArduPilot: SITL at `STRAKE_SITL_TCP` (`127.0.0.1:5760`), with logs in
    /// its log folder. Lists them, downloads the first exactly (compared with the file in
    /// `STRAKE_SITL_LOGS`), and deletes the second. Run by hand:
    /// `STRAKE_SITL_TCP=127.0.0.1:5760 STRAKE_SITL_LOGS=… cargo test -p strake sitl_ftp -- --ignored`.
    #[test]
    #[ignore = "needs a running SITL"]
    fn sitl_ftp_lists_downloads_and_deletes() {
        use download::{Job, Status};
        let (Ok(addr), Ok(logs)) = (std::env::var("STRAKE_SITL_TCP"), std::env::var("STRAKE_SITL_LOGS")) else {
            panic!("set STRAKE_SITL_TCP and STRAKE_SITL_LOGS");
        };
        let dialect = tlog::Dialect::bundled();
        let dir = std::env::temp_dir().join(format!("strake-sitl-ftp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let downloads = Arc::new(Mutex::new(download::Downloads { want_list: true, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, dl2, rec) = (stop.clone(), downloads.clone(), dir.join("r.tlog"));
        let h = std::thread::spawn(move || {
            let control = Control::default();
            let rates = Mutex::new(Rates::default());
            let shared = Shared { rates: &rates, control: &control, downloads: &dl2 };
            run(&Source::Tcp(addr), &rec, dialect, &stop2, shared, |_| control.unread.store(false, Ordering::Relaxed))
        });
        let wait = |what: &str, ok: &dyn Fn(&download::Downloads) -> bool| {
            let until = Instant::now() + Duration::from_secs(600);
            while Instant::now() < until {
                {
                    let d = download_lock(&downloads);
                    if ok(&d) {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("{what}: {:?}", download_lock(&downloads));
        };
        wait("listed", &|d| d.entries.is_some() || d.list_note.is_some());
        let entries = download_lock(&downloads).entries.clone().expect("listed");
        eprintln!("listed in {:?}: {entries:?}", download_lock(&downloads).dir);
        assert!(entries.len() >= 2, "{entries:?}");
        // Every log, each exactly.
        for (i, e) in entries.iter().enumerate() {
            download_lock(&downloads).jobs.push(Job::new(e.clone(), dir.join(format!("{i}.bin"))));
        }
        let t = Instant::now();
        wait("downloaded", &|d| d.jobs.iter().all(|j| matches!(j.status, Status::Done(_) | Status::Failed(_))));
        let mut bytes = 0;
        for (e, j) in entries.iter().zip(download_lock(&downloads).jobs.clone()) {
            let Status::Done(p) = j.status else { panic!("{:?}", j.status) };
            let name = e.path.rsplit('/').next().unwrap();
            let want = std::fs::read(std::path::Path::new(&logs).join(name)).unwrap();
            assert!(std::fs::read(&p).unwrap() == want, "{name} exact");
            bytes += want.len();
        }
        let secs = t.elapsed().as_secs_f64();
        eprintln!("{bytes} bytes in {secs:.1} s: {:.0} kB/s", bytes as f64 / secs / 1000.0);
        // Delete the second.
        let second = entries[1].path.rsplit('/').next().unwrap().to_string();
        download_lock(&downloads).delete.push(entries[1].id);
        wait("deleted", &|d| !d.busy());
        assert!(download_lock(&downloads).list_note.is_none(), "{:?}", download_lock(&downloads).list_note);
        assert!(!std::path::Path::new(&logs).join(&second).exists(), "deleted on the vehicle");
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Against a real ArduPilot that logs to a flash chip: SITL at `STRAKE_SITL_TCP`, started
    /// with LOG_BACKEND_TYPE 4 (its emulated chip, `dataflash.bin`). Lists the logs by
    /// LOG_REQUEST, downloads each, checks each reads as a DataFlash log, and downloads the
    /// first again to the same bytes (and, given `STRAKE_SITL_BLOCK_COMPARE`, to that file's).
    /// `STRAKE_SITL_BLOCK_ERASE` also erases the logs, and checks the list is empty after.
    /// Run by hand, with LOG_DISARMED 0 so the list stays as it is:
    /// `STRAKE_SITL_TCP=127.0.0.1:5760 cargo test -p strake sitl_block -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a running SITL with LOG_BACKEND_TYPE 4"]
    fn sitl_block_lists_and_downloads() {
        use download::{Job, Status};
        let addr = std::env::var("STRAKE_SITL_TCP").expect("set STRAKE_SITL_TCP");
        let dialect = tlog::Dialect::bundled();
        let dir = std::env::temp_dir().join(format!("strake-sitl-block-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let downloads = Arc::new(Mutex::new(download::Downloads { want_list: true, ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, dl2, rec) = (stop.clone(), downloads.clone(), dir.join("r.tlog"));
        let h = std::thread::spawn(move || {
            let control = Control::default();
            let rates = Mutex::new(Rates::default());
            let shared = Shared { rates: &rates, control: &control, downloads: &dl2 };
            run(&Source::Tcp(addr), &rec, dialect, &stop2, shared, |_| control.unread.store(false, Ordering::Relaxed))
        });
        let wait = |what: &str, ok: &dyn Fn(&download::Downloads) -> bool| {
            let until = Instant::now() + Duration::from_secs(600);
            while Instant::now() < until {
                if ok(&download_lock(&downloads)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("{what}: {:?}", download_lock(&downloads));
        };
        wait("listed", &|d| d.entries.is_some() || d.list_note.is_some());
        let entries = download_lock(&downloads).entries.clone().expect("listed");
        assert_eq!(download_lock(&downloads).via, Some(download::Via::LogRequest));
        eprintln!("listed: {entries:?}");
        assert!(!entries.is_empty());
        for (i, e) in entries.iter().enumerate() {
            download_lock(&downloads).jobs.push(Job::new(e.clone(), dir.join(format!("{i}.bin"))));
        }
        download_lock(&downloads).jobs.push(Job::new(entries[0].clone(), dir.join("again.bin")));
        let t = Instant::now();
        wait("downloaded", &|d| !d.busy());
        let jobs = download_lock(&downloads).jobs.clone();
        let mut bytes = 0;
        for j in &jobs {
            let Status::Done(p) = &j.status else { panic!("{:?}", j.status) };
            let n = std::fs::metadata(p).unwrap().len();
            bytes += n;
            let log = dataflash::parse_file(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            eprintln!("{}: {n} bytes (listed {}), {} message types", p.display(), j.entry.size, log.messages.len());
            assert!(log.messages.len() > 10);
            assert!(n <= j.entry.size as u64);
        }
        let secs = t.elapsed().as_secs_f64();
        eprintln!("{bytes} bytes in {secs:.1} s: {:.0} kB/s", bytes as f64 / secs / 1000.0);
        let path = |j: &Job| match &j.status {
            Status::Done(p) => p.clone(),
            s => panic!("{s:?}"),
        };
        assert!(std::fs::read(path(&jobs[0])).unwrap() == std::fs::read(path(jobs.last().unwrap())).unwrap());
        // The first log as another tool downloaded it (pymavlink's LOG_REQUEST_DATA), if given.
        if let Ok(other) = std::env::var("STRAKE_SITL_BLOCK_COMPARE") {
            assert!(std::fs::read(path(&jobs[0])).unwrap() == std::fs::read(other).unwrap(), "as pymavlink has it");
        }
        // Erase (only when asked: it erases the SITL's logs), and the list is empty after.
        if std::env::var("STRAKE_SITL_BLOCK_ERASE").is_ok() {
            download_lock(&downloads).erase = true;
            wait("erased", &|d| !d.busy());
            let d = download_lock(&downloads);
            assert_eq!(d.entries.as_ref().map(Vec::len), Some(0), "{:?}", d.list_note);
        }
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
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
            run(
                &source,
                &rec,
                dialect,
                &stop2,
                Shared { rates: &rates2, control: &control, downloads: &Default::default() },
                |_| control.unread.store(false, Ordering::Relaxed),
            )
        });
        listening(&dir.join("r.tlog"));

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
        let until = Instant::now() + Duration::from_secs(20);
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
        // The last answer reaches its row.
        let end = Instant::now() + Duration::from_secs(20);
        while lock(&rates).rows.iter().any(|r| !matches!(r.state, RateState::Answered(_))) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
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

    /// Wait for a link's thread to listen: it makes its recording once it does.
    fn listening(recording: &std::path::Path) {
        let end = Instant::now() + Duration::from_secs(20);
        while !recording.exists() {
            assert!(Instant::now() < end, "listening");
            std::thread::sleep(Duration::from_millis(2));
        }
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
            run(
                &source,
                &rec,
                dialect,
                &stop2,
                Shared { rates: &Default::default(), control: &control2, downloads: &Default::default() },
                |u| {
                    tx.send(u).unwrap();
                    control2.unread.store(false, Ordering::Relaxed);
                },
            )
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

    /// A wss bridge that comes back with another self-signed certificate after a cut: the
    /// session ends there (trying again won't change it), with the new one refused for the
    /// app to offer trusting, rather than connecting again for ever.
    #[test]
    fn a_new_certificate_after_a_cut_ends_the_session() {
        use sha2::Digest;
        let dialect = tlog::Dialect::bundled();
        let config = |key: &rcgen::CertifiedKey<rcgen::KeyPair>| {
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            Arc::new(
                rustls::ServerConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()
                    .unwrap()
                    .with_no_client_auth()
                    .with_single_cert(
                        vec![key.cert.der().clone()],
                        rustls::pki_types::PrivateKeyDer::Pkcs8(key.signing_key.serialize_der().into()),
                    )
                    .unwrap(),
            )
        };
        let (old, new) = (
            rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap(),
            rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap(),
        );
        let fp = |k: &rcgen::CertifiedKey<rcgen::KeyPair>| -> ws::Fingerprint {
            sha2::Sha256::digest(k.cert.der().as_ref()).into()
        };
        let (trusted, changed) = (fp(&old), fp(&new));
        let (first, then) = (config(&old), config(&new));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for (k, conn) in listener.incoming().enumerate() {
                let Ok(tcp) = conn else { return };
                let cfg = if k == 0 { first.clone() } else { then.clone() };
                let tls = rustls::StreamOwned::new(rustls::ServerConnection::new(cfg).unwrap(), tcp);
                if let Ok(mut w) = tungstenite::accept(tls) {
                    for seq in 0..5u8 {
                        let mut p = 0u32.to_le_bytes().to_vec();
                        p.extend([2, 3, 0, 4, 3]);
                        w.send(tungstenite::Message::binary(tlog::encode(dialect, 0, 1, 1, seq, &p).unwrap())).unwrap();
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
        });
        let dir = std::env::temp_dir().join(format!("strake-wss-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = Source::parse(&format!("wss://localhost:{port}")).unwrap();
        let control = Arc::new(Control { cert: ws::Trust::new(vec![trusted]), ..Default::default() });
        let (control2, rec) = (control.clone(), dir.join("c.tlog"));
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let shared = Shared { rates: &Default::default(), control: &control2, downloads: &Default::default() };
            let why = run(&source, &rec, dialect, &stop, shared, |_| {
                control2.unread.store(false, Ordering::Relaxed);
            });
            let _ = done.send(why);
        });
        let why = ended.recv_timeout(Duration::from_secs(20)).expect("the session ended, not connecting for ever");
        assert!(why.contains("isn't trusted"), "{why}");
        assert_eq!(control.cert.refused(), Some(changed));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A WebSocket server that works as Mission Planner's does (port 56781): its handshake
    /// matches headers by exact case, and each binary message holds one MAVLink frame, both
    /// ways. Telemetry comes in, and a rate request goes out as one masked binary message.
    #[test]
    fn websocket_as_mission_planner_serves_it() {
        use std::io::BufRead;
        let dialect = tlog::Dialect::bundled();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        let dir = std::env::temp_dir().join(format!("strake-ws-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let rates = Arc::new(Mutex::new(Rates::default()));
        let (stop2, rates2, rec) = (stop.clone(), rates.clone(), dir.join("w.tlog"));
        let source = Source::parse(&format!("ws://127.0.0.1:{}", addr.port())).unwrap();
        let (tx, updates) = std::sync::mpsc::channel();
        let h = std::thread::spawn(move || {
            let control = Control::default();
            run(
                &source,
                &rec,
                dialect,
                &stop2,
                Shared { rates: &rates2, control: &control, downloads: &Default::default() },
                |u| {
                    tx.send(u).unwrap();
                    control.unread.store(false, Ordering::Relaxed);
                },
            )
        });
        let (s, _) = server.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut r = std::io::BufReader::new(s.try_clone().unwrap());
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(r.read_line(&mut head).unwrap() > 0, "{head}");
        }
        // Mission Planner's own tests (Utilities/httpserver.cs).
        assert!(head.contains(" / ") && head.contains("Upgrade: websocket"), "{head}");
        let start = head.find("Sec-WebSocket-Key:").expect("the key, by exact case") + 19;
        let key = &head[start..start + head[start..].find('\r').unwrap()];
        let mut w = s;
        write!(
            w,
            "HTTP/1.1 101 WebSocket Protocol Handshake\r\nUpgrade: WebSocket\r\nConnection: upgrade\r\n\
             Sec-WebSocket-Accept: {}\r\nServer: Mission Planner\r\n\r\n",
            tungstenite::handshake::derive_accept_key(key.as_bytes())
        )
        .unwrap();
        let hb = |seq: u8| {
            let mut p = 0u32.to_le_bytes().to_vec();
            p.extend([2, 3, 0, 4, 3]);
            tlog::encode(dialect, 0, 1, 1, seq, &p).unwrap()
        };
        let message = |f: &[u8]| [&[0x82, f.len() as u8][..], f].concat();
        for k in 0..3 {
            w.write_all(&message(&hb(k))).unwrap();
        }
        let u = until(&updates, "3 heartbeats", |u| u.stats.frames == 3);
        assert_eq!(u.log.messages["HEARTBEAT"].len(), 3);
        // A rate request goes out once the vehicle is known.
        lock(&rates).rows =
            vec![RateRow { msgid: 30, name: String::new(), rate: Rate::Hz(10.0), state: RateState::Queued }];
        w.write_all(&message(&hb(3))).unwrap();
        let mut b = [0u8; 2];
        r.read_exact(&mut b).unwrap();
        assert_eq!(b[0], 0x82, "one binary message");
        assert_eq!(b[1] & 0x80, 0x80, "masked, as a client's must be");
        let n = (b[1] & 0x7f) as usize;
        let mut mask = [0u8; 4];
        r.read_exact(&mut mask).unwrap();
        let mut f = vec![0u8; n];
        r.read_exact(&mut f).unwrap();
        for (i, x) in f.iter_mut().enumerate() {
            *x ^= mask[i % 4];
        }
        let (id, ..) = tlog::frame_parts(&f).expect("one whole MAVLink frame");
        assert_eq!(id, 76, "COMMAND_LONG");
        stop.store(true, Ordering::Relaxed);
        assert_eq!(h.join().unwrap(), "stopped");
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
            run(
                &source,
                &rec2,
                dialect,
                &stop2,
                Shared { rates: &Default::default(), control: &control, downloads: &Default::default() },
                |u| {
                    tx.send(u).unwrap();
                    control.unread.store(false, Ordering::Relaxed);
                },
            )
        });
        listening(&dir.join("rec.tlog"));
        let out = UdpSocket::bind("127.0.0.1:0").unwrap();
        for f in &frames {
            out.send_to(f, addr).unwrap();
        }
        let last = until(&updates, "every frame", |u| u.stats.frames == 100);
        stop.store(true, Ordering::Relaxed);
        assert_eq!(h.join().unwrap(), "stopped");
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
