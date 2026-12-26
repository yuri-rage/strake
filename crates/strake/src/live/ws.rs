//! WebSocket links (`ws://`, `wss://`): Mission Planner's server (port 56781 on the computer
//! running it), and bridges that pass MAVLink through, such as Glareshield's. Each way, every
//! binary message holds MAVLink frames (Mission Planner sends one a message, and reads one a
//! message, so Strake sends each frame as its own). Text messages (a bridge's own JSON) are
//! skipped.
//!
//! `wss://` checks the server's certificate against the usual authorities. A bridge with a
//! self-signed certificate is refused until the user trusts that certificate by its SHA-256
//! fingerprint, which is then kept for that host and port (`Settings::trusted_certs`).

use sha2::Digest;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// A SHA-256 certificate fingerprint.
pub type Fingerprint = [u8; 32];

/// The certificates trusted for a link's host, and the one it was refused for, if any.
#[derive(Debug, Default)]
pub struct Trust {
    pub pinned: Vec<Fingerprint>,
    /// The certificate of the last server refused as untrusted.
    pub refused: Arc<Mutex<Option<Fingerprint>>>,
}

impl Trust {
    pub fn new(pinned: Vec<Fingerprint>) -> Trust {
        Trust { pinned, refused: Default::default() }
    }

    pub fn refused(&self) -> Option<Fingerprint> {
        *self.refused.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// `AB:CD:…`, as browsers show a certificate's fingerprint.
pub fn fingerprint_text(f: &Fingerprint) -> String {
    f.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// [`fingerprint_text`] read back.
pub fn parse_fingerprint(s: &str) -> Option<Fingerprint> {
    let bytes: Vec<u8> = s.split(':').map(|h| u8::from_str_radix(h, 16).ok()).collect::<Option<_>>()?;
    bytes.try_into().ok()
}

/// Whether `url` is a WebSocket address (`ws://`, `wss://`), of any case.
pub fn is_url(s: &str) -> bool {
    let l = s.trim().to_ascii_lowercase();
    l.starts_with("ws://") || l.starts_with("wss://")
}

fn secure(url: &str) -> bool {
    url.trim().to_ascii_lowercase().starts_with("wss://")
}

/// Check a WebSocket address: a host, and a port if one is given.
pub fn check(url: &str) -> Result<(), String> {
    let req = url.into_client_request().map_err(|e| format!("not a WebSocket address: {e}"))?;
    match req.uri().host() {
        Some(h) if !h.is_empty() => Ok(()),
        _ => Err("missing the host (ws://HOST:PORT)".into()),
    }
}

/// `host:port`, the host in lowercase (as a host name is matched) and the port given or the
/// scheme's (80, 443): what a trusted certificate is kept for.
pub fn host_port(url: &str) -> Option<String> {
    let req = url.into_client_request().ok()?;
    let host = req.uri().host()?.to_ascii_lowercase();
    let port = req.uri().port_u16().unwrap_or(if secure(url) { 443 } else { 80 });
    Some(format!("{host}:{port}"))
}

/// The address to show: without its query (a pairing token), user name or password, and
/// without a lone trailing `/`.
pub fn display(url: &str) -> String {
    let url = url.trim();
    let url = url.split(['?', '#']).next().unwrap_or(url);
    let (scheme, rest) = url.split_once("://").unwrap_or(("ws", url));
    // A user name or password is in the host part only: an @ in the path stays.
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let path = if path == "/" { "" } else { path };
    format!("{}://{host}{path}", scheme.to_ascii_lowercase())
}

/// An open WebSocket, and what is left of the last message read.
pub struct Ws {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    pending: Vec<u8>,
    at: usize,
}

/// Why a link was cut, and whether connecting again may help.
pub struct Cut {
    pub why: String,
    pub retry: bool,
}

impl Ws {
    /// Connect, and open the WebSocket. `connect` makes the TCP connection (the same as a
    /// `tcp:` link's).
    pub fn open(
        url: &str,
        stop: &AtomicBool,
        trust: &Trust,
        connect: impl Fn(&str, &AtomicBool) -> Result<TcpStream, String>,
    ) -> Result<Ws, String> {
        let req = url.into_client_request().map_err(|e| format!("not a WebSocket address: {e}"))?;
        let addr = host_port(url).ok_or("missing the host (ws://HOST:PORT)")?;
        let stream = connect(&addr, stop)?;
        let _ = stream.set_nodelay(true);
        // The handshake has a few seconds; reads wait less after it.
        stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
        let connector = if secure(url) {
            tungstenite::Connector::Rustls(Arc::new(tls_config(trust)?))
        } else {
            tungstenite::Connector::Plain
        };
        *trust.refused.lock().unwrap_or_else(|p| p.into_inner()) = None;
        let ws = match tungstenite::client_tls_with_config(req, stream, None, Some(connector)) {
            Ok((ws, _)) => ws,
            Err(tungstenite::HandshakeError::Interrupted(_)) => {
                return Err(format!("{}: no answer to the WebSocket request", display(url)))
            }
            Err(tungstenite::HandshakeError::Failure(e)) => {
                return Err(match (e, trust.refused()) {
                    (_, Some(_)) => format!("{}: the server's certificate isn't trusted", display(url)),
                    (tungstenite::Error::Http(r), _) => refused(&r),
                    (e, _) => format!("{}: {e}", display(url)),
                })
            }
        };
        let mut w = Ws { ws, pending: Vec::new(), at: 0 };
        w.set_wait(super::READ_WAIT);
        Ok(w)
    }

    pub fn set_wait(&mut self, d: Duration) {
        let _ = self.tcp().set_read_timeout(Some(d));
    }

    fn tcp(&self) -> &TcpStream {
        match self.ws.get_ref() {
            MaybeTlsStream::Plain(s) => s,
            MaybeTlsStream::Rustls(s) => &s.sock,
            _ => unreachable!("only plain and rustls streams are made"),
        }
    }

    pub fn peer(&self) -> Option<SocketAddr> {
        self.tcp().peer_addr().ok()
    }

    /// Bytes received (what fits of a message; the rest comes next); Ok(None) when nothing
    /// came in the timeout, or a message that isn't MAVLink.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Cut> {
        if self.at < self.pending.len() {
            return Ok(Some(self.take(buf)));
        }
        let lost = |why: String| Cut { why, retry: true };
        match self.ws.read() {
            // (an empty one is nothing received)
            Ok(Message::Binary(b)) if b.is_empty() => Ok(None),
            Ok(Message::Binary(b)) => {
                self.pending.clear();
                self.pending.extend_from_slice(&b);
                self.at = 0;
                Ok(Some(self.take(buf)))
            }
            Ok(Message::Close(frame)) => Err(closed(frame)),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) =>
            {
                Ok(None)
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                Err(lost("the connection was closed".into()))
            }
            Err(e) => Err(lost(e.to_string())),
        }
    }

    fn take(&mut self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(self.pending.len() - self.at);
        buf[..n].copy_from_slice(&self.pending[self.at..self.at + n]);
        self.at += n;
        n
    }

    /// Send one MAVLink frame, as a binary message.
    pub fn send(&mut self, frame: &[u8]) -> Result<(), String> {
        self.ws.send(Message::binary(frame.to_vec())).map_err(|e| e.to_string())
    }
}

/// The server closed the WebSocket: why, as it says. A bridge refusing the pairing token
/// (Glareshield's: 4001 missing, 4003 wrong) won't let it in by trying again.
fn closed(frame: Option<tungstenite::protocol::CloseFrame>) -> Cut {
    let Some(f) = frame else { return Cut { why: "the server closed the WebSocket".into(), retry: true } };
    let code = u16::from(f.code);
    let reason = f.reason.as_str().trim();
    let why = match (code, reason) {
        (4001, _) => "the bridge needs a pairing token: add ?token=… to the address".to_string(),
        (4003, _) => "the bridge refused the pairing token".to_string(),
        (_, "") => format!("the server closed the WebSocket (code {code})"),
        (_, r) => format!("the server closed the WebSocket: {r}"),
    };
    let retry = !matches!(f.code, CloseCode::Policy | CloseCode::Library(4001 | 4003));
    Cut { why, retry }
}

/// A refused handshake: the HTTP status, and the server's own words when it gives some
/// (Glareshield's bridge says which Origin or token it refused).
fn refused(r: &tungstenite::handshake::client::Response) -> String {
    let status = r.status();
    let body = r.body().as_deref().map(String::from_utf8_lossy).unwrap_or_default();
    let body = body.trim();
    let what = match status.as_u16() {
        404 => "no WebSocket at this address".to_string(),
        _ => format!("the server refused the WebSocket (HTTP {})", status.as_u16()),
    };
    if body.is_empty() || body.len() > 200 {
        what
    } else {
        format!("{what}: {body}")
    }
}

/// TLS for `wss://`: the usual authorities, or a certificate the user trusted.
fn tls_config(trust: &Trust) -> Result<rustls::ClientConfig, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let roots = Arc::new(rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() });
    let inner = rustls::client::WebPkiServerVerifier::builder_with_provider(roots, provider.clone())
        .build()
        .map_err(|e| e.to_string())?;
    let verifier = Verifier { inner, pinned: trust.pinned.clone(), refused: trust.refused.clone() };
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth())
}

/// The usual check, then the certificates the user trusted for the host (a self-signed
/// bridge). A certificate refused is kept, to offer trusting it.
#[derive(Debug)]
struct Verifier {
    inner: Arc<rustls::client::WebPkiServerVerifier>,
    pinned: Vec<Fingerprint>,
    refused: Arc<Mutex<Option<Fingerprint>>>,
}

impl rustls::client::danger::ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        match self.inner.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now) {
            Err(e @ rustls::Error::InvalidCertificate(_)) => {
                let f: Fingerprint = sha2::Sha256::digest(end_entity.as_ref()).into();
                if self.pinned.contains(&f) {
                    return Ok(rustls::client::danger::ServerCertVerified::assertion());
                }
                *self.refused.lock().unwrap_or_else(|p| p.into_inner()) = Some(f);
                Err(e)
            }
            r => r,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert!(is_url("ws://localhost:56781"));
        assert!(is_url(" WSS://bridge.local/?token=x"));
        assert!(!is_url("tcp:5760"));
        assert_eq!(check("ws://localhost:56781"), Ok(()));
        assert!(check("ws://").is_err());
        assert_eq!(host_port("ws://localhost:56781").as_deref(), Some("localhost:56781"));
        assert_eq!(host_port("wss://bridge.local/?token=x").as_deref(), Some("bridge.local:443"));
        assert_eq!(host_port("ws://10.0.0.2").as_deref(), Some("10.0.0.2:80"));
        assert_eq!(host_port("ws://[::1]:56781").as_deref(), Some("[::1]:56781"));
        // The token isn't shown, nor kept in a recording's name.
        assert_eq!(display("wss://192.168.1.69:56781/?token=secret"), "wss://192.168.1.69:56781");
        assert_eq!(display("ws://localhost:56781/websocket/raw"), "ws://localhost:56781/websocket/raw");
        assert_eq!(display("WS://user:pw@host:1/"), "ws://host:1");
        assert_eq!(display("ws://host:1/feed/@v2"), "ws://host:1/feed/@v2");
        assert_eq!(display("ws://u@host:1/a@b/"), "ws://host:1/a@b/");
        // Trusted by host name, whatever its case.
        assert_eq!(host_port("wss://Bridge.LOCAL:8443").as_deref(), Some("bridge.local:8443"));
    }

    #[test]
    fn fingerprints_read_back() {
        let f: Fingerprint = std::array::from_fn(|i| i as u8 * 7);
        let t = fingerprint_text(&f);
        assert!(t.starts_with("00:07:0E:15"));
        assert_eq!(parse_fingerprint(&t), Some(f));
        assert_eq!(parse_fingerprint("00:07"), None);
    }

    /// A bridge with a self-signed certificate: refused, with its fingerprint kept, until
    /// that fingerprint is trusted; then MAVLink comes through.
    #[test]
    fn self_signed_certificates_are_trusted_by_fingerprint() {
        let key = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let cert = key.cert.der().clone();
        let want: Fingerprint = sha2::Sha256::digest(cert.as_ref()).into();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let server = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![cert],
                    rustls::pki_types::PrivateKeyDer::Pkcs8(key.signing_key.serialize_der().into()),
                )
                .unwrap(),
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            for _ in 0..2 {
                let (tcp, _) = listener.accept().unwrap();
                let tls = rustls::StreamOwned::new(rustls::ServerConnection::new(server.clone()).unwrap(), tcp);
                // The first is refused by the client, mid-handshake.
                if let Ok(mut ws) = tungstenite::accept(tls) {
                    ws.send(Message::binary(vec![0xFD, 1, 2])).unwrap();
                    let _ = ws.read();
                }
            }
        });
        let url = format!("wss://localhost:{port}");
        let stop = AtomicBool::new(false);
        let trust = Trust::default();
        let e = Ws::open(&url, &stop, &trust, super::super::tcp_connect).err().unwrap();
        assert!(e.contains("isn't trusted"), "{e}");
        assert_eq!(trust.refused(), Some(want));
        let trust = Trust::new(vec![want]);
        let mut ws = Ws::open(&url, &stop, &trust, super::super::tcp_connect).unwrap();
        let mut buf = [0u8; 2];
        let mut got = Vec::new();
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while got.len() < 3 && std::time::Instant::now() < end {
            if let Ok(Some(n)) = ws.read(&mut buf) {
                got.extend_from_slice(&buf[..n]);
            }
        }
        // (a message larger than the buffer comes in parts)
        assert_eq!(got, [0xFD, 1, 2]);
        assert_eq!(trust.refused(), None);
        drop(ws);
        h.join().unwrap();
    }

    /// Against a real server at `STRAKE_WS_URL` (Mission Planner's, a Glareshield bridge):
    /// MAVLink comes through, a self-signed certificate once trusted. Run by hand:
    /// `STRAKE_WS_URL=wss://localhost:56781/?token=… cargo test -p strake real_websocket -- --ignored`.
    #[test]
    #[ignore = "needs a running WebSocket server"]
    fn real_websocket_server() {
        let url = std::env::var("STRAKE_WS_URL").expect("set STRAKE_WS_URL");
        let stop = AtomicBool::new(false);
        let trust = Trust::default();
        let mut ws = match Ws::open(&url, &stop, &trust, super::super::tcp_connect) {
            Ok(ws) => ws,
            Err(e) => {
                let f = trust.refused().unwrap_or_else(|| panic!("{e}"));
                eprintln!("{e}; trusting {}", fingerprint_text(&f));
                Ws::open(&url, &stop, &Trust::new(vec![f]), super::super::tcp_connect).unwrap()
            }
        };
        let mut dec = tlog::Decoder::new();
        let dialect = tlog::Dialect::bundled();
        let mut buf = [0u8; 4096];
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while dec.frames() < 20 && std::time::Instant::now() < end {
            match ws.read(&mut buf) {
                Ok(Some(n)) => dec.push_bytes(&buf[..n], 0, dialect, |_| {}),
                Ok(None) => {}
                Err(c) => panic!("{}", c.why),
            }
        }
        eprintln!("{} frames, {} with bad checksums", dec.frames(), dec.bad_crc());
        assert!(dec.frames() >= 20);
        assert_eq!(dec.bad_crc(), 0);
    }

    #[test]
    fn token_refusals_are_final() {
        let close = |code: u16| {
            closed(Some(tungstenite::protocol::CloseFrame { code: CloseCode::from(code), reason: "".into() }))
        };
        assert!(!close(4001).retry);
        assert!(close(4001).why.contains("pairing token"));
        assert!(!close(4003).retry);
        assert!(close(1001).retry);
        assert!(closed(None).retry);
    }
}
