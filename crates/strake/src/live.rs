//! Live MAVLink: a log that fills as a vehicle (SITL, or one on the bench) sends telemetry.
//!
//! A thread owns the socket and a [`tlog::Decoder`]. Every frame received is written to a
//! recording (an ordinary .tlog), and every so often the thread makes a complete
//! [`Log`] of what has come so far, with its tracks, and hands it to the app, which swaps it
//! in under the same log id (`LoadedLog::replace`). Panes never see a log change under them.
//!
//! Strake only listens: nothing is sent on the link.

use crate::state::{Bg, LogId};
use crate::util::Track;
use logcore::Log;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where telemetry comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Listen for UDP datagrams on this address (`0.0.0.0:14550`).
    Udp(String),
    /// Connect to a TCP server (`127.0.0.1:5760`, SITL's first serial port).
    Tcp(String),
}

impl Source {
    /// `udp:14550`, `udp:0.0.0.0:14550`, `tcp:127.0.0.1:5760`, `tcp:5760` (localhost).
    pub fn parse(s: &str) -> Result<Source, String> {
        let s = s.trim();
        let (kind, rest) = s.split_once(':').ok_or("expected udp:PORT, udp:HOST:PORT or tcp:HOST:PORT")?;
        let addr = |default_host: &str| -> Result<String, String> {
            let full = if rest.contains(':') { rest.to_string() } else { format!("{default_host}:{rest}") };
            let (_, port) = full.rsplit_once(':').ok_or("missing port")?;
            port.parse::<u16>().map_err(|_| format!("bad port \"{port}\""))?;
            Ok(full)
        };
        match kind.to_ascii_lowercase().as_str() {
            "udp" => Ok(Source::Udp(addr("0.0.0.0")?)),
            "tcp" => Ok(Source::Tcp(addr("127.0.0.1")?)),
            k => Err(format!("unknown kind \"{k}\": use udp or tcp")),
        }
    }

    /// As [`Source::parse`] reads it back.
    pub fn spec(&self) -> String {
        match self {
            Source::Udp(a) => format!("udp:{a}"),
            Source::Tcp(a) => format!("tcp:{a}"),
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
}

/// The state of a live log, kept with it (`LoadedLog::live`).
pub struct Link {
    pub source: Source,
    pub recording: PathBuf,
    pub stats: Stats,
    /// Why it ended; None while it runs.
    pub ended: Option<String>,
    stop: Arc<AtomicBool>,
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
    directories::ProjectDirs::from("org", "ardupilot-tools", "strake").map(|d| d.data_dir().join("recordings"))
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
}

impl Conn {
    fn open(source: &Source, stop: &AtomicBool) -> Result<Conn, String> {
        let resolve = |a: &str| -> Result<SocketAddr, String> {
            a.to_socket_addrs().map_err(|e| format!("{a}: {e}"))?.next().ok_or_else(|| format!("{a}: no address"))
        };
        let timeout = Some(Duration::from_millis(100));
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
        }
    }

    /// Bytes received, and from where; Ok(None) when nothing came in the timeout.
    fn read(&mut self, buf: &mut [u8]) -> Result<Option<(usize, Option<SocketAddr>)>, String> {
        let r = match self {
            Conn::Udp(s) => s.recv_from(buf).map(|(n, a)| (n, Some(a))),
            Conn::Tcp(s) => match s.read(buf) {
                Ok(0) => return Err("the connection was closed".into()),
                r => r.map(|n| (n, s.peer_addr().ok())),
            },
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
    };
    std::thread::Builder::new()
        .name(format!("live {}", source.name()))
        .spawn(move || {
            let reason = crate::util::guarded("The live connection", || {
                Ok::<_, String>(run(&source, &recording, &dialect, &stop, |u| {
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
    let snapshot = |dec: &mut tlog::Decoder, stats: &Stats, rec: &mut std::io::BufWriter<std::fs::File>| {
        let _ = rec.flush();
        let mut log = dec.log(dialect).ok()?;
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
                let now_us = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_micros() as i64);
                let stamp = (now_us as u64).to_be_bytes();
                dec.push_bytes(&buf[..n], now_us, dialect, |frame| {
                    if rec_err.is_none() {
                        if let Err(e) = rec.write_all(&stamp).and_then(|_| rec.write_all(frame)) {
                            rec_err = Some(e.to_string());
                        }
                    }
                });
                stats.bytes += n as u64;
                stats.last_rx = Some(Instant::now());
                stats.peer = peer;
            }
            Ok(None) => {}
            Err(e) => break e,
        }
        stats.frames = dec.frames();
        stats.bad_crc = dec.bad_crc();
        stats.duplicates = dec.duplicates();
        let now = Instant::now();
        if now.duration_since(rate_mark.0) >= Duration::from_secs(1) {
            stats.rate = (stats.frames - rate_mark.1) as f64 / now.duration_since(rate_mark.0).as_secs_f64();
            rate_mark = (now, stats.frames);
        }
        if stats.frames > snapped && now >= next_snapshot {
            let t = Instant::now();
            if let Some(u) = snapshot(&mut dec, &stats, &mut rec) {
                send(u);
            }
            snapped = stats.frames;
            next_snapshot = Instant::now() + next_delay(t.elapsed());
        }
    };
    if let Some(u) = snapshot(&mut dec, &stats, &mut rec).filter(|_| stats.frames > snapped) {
        send(u);
    }
    let _ = rec.flush();
    match rec_err {
        Some(e) => format!("{reason} (the recording failed: {e})"),
        None => reason,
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
        assert!(Source::parse("serial:/dev/ttyACM0").is_err());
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
        let h = std::thread::spawn(move || run(&source, &rec2, dialect, &stop2, |u| tx.send(u).unwrap()));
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
