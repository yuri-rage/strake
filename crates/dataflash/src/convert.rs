//! Lossless-as-possible conversions between binary and text DataFlash logs, and
//! location anonymization of binary logs.
//!
//! The text format is the common one ("NAME, v1, v2, ..." with FMT lines first),
//! with scaled types written as exact decimals (c/C/e/E: 2 places, L: 7 places)
//! so a bin → text → bin round trip reproduces every numeric field bit-for-bit.

use crate::{decode_str, scan_with, type_size, Error, Fmt, FMT_ID, FMT_LEN, HEAD1, HEAD2};
use std::collections::HashMap;
use std::fmt::Write;

fn fixed(v: i64, places: u32) -> String {
    let p = 10i64.pow(places);
    let sign = if v < 0 { "-" } else { "" };
    let a = v.unsigned_abs();
    format!("{sign}{}.{:0width$}", a / p as u64, a % p as u64, width = places as usize)
}

fn le<const N: usize>(b: &[u8]) -> [u8; N] {
    b[..N].try_into().unwrap()
}

/// NaN bit pattern ArduPilot writes for "no value" floats; plain "NaN" in text maps to it.
const AP_NAN32: u32 = 0x7fc0_4152;

fn f32_text(v: f32) -> String {
    if v.is_nan() && v.to_bits() != AP_NAN32 {
        format!("NaN:0x{:08x}", v.to_bits())
    } else {
        v.to_string()
    }
}

fn f64_text(v: f64) -> String {
    if v.is_nan() && v.to_bits() != f64::NAN.to_bits() {
        format!("NaN:0x{:016x}", v.to_bits())
    } else {
        v.to_string()
    }
}

fn parse_f32(v: &str) -> Result<f32, String> {
    if let Some(h) = v.strip_prefix("NaN:0x") {
        return u32::from_str_radix(h, 16).map(f32::from_bits).map_err(|_| format!("bad NaN {v:?}"));
    }
    if v.eq_ignore_ascii_case("nan") {
        return Ok(f32::from_bits(AP_NAN32));
    }
    v.parse().map_err(|_| format!("bad float {v:?}"))
}

fn parse_f64(v: &str) -> Result<f64, String> {
    if let Some(h) = v.strip_prefix("NaN:0x") {
        return u64::from_str_radix(h, 16).map(f64::from_bits).map_err(|_| format!("bad NaN {v:?}"));
    }
    v.parse().map_err(|_| format!("bad float {v:?}"))
}

/// Escape a fixed-size char field so it survives a text round trip exactly:
/// trailing NUL padding is dropped; backslash, control and non-ASCII bytes, embedded
/// NULs, leading/trailing spaces and (unless `last`) commas become `\xNN`.
pub(crate) fn escape_str(b: &[u8], last: bool) -> String {
    let end = b.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    let b = &b[..end];
    let mut s = String::with_capacity(b.len());
    for (i, &c) in b.iter().enumerate() {
        let edge_space = c == b' ' && (i == 0 || i + 1 == b.len());
        if c == b'\\' {
            s.push_str("\\\\");
        } else if !(0x20..0x7f).contains(&c) || edge_space || (c == b',' && !last) {
            let _ = write!(s, "\\x{c:02x}");
        } else {
            s.push(c as char);
        }
    }
    s
}

/// Inverse of [`escape_str`].
pub(crate) fn unescape_str(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            if b[i + 1] == b'\\' {
                out.push(b'\\');
                i += 2;
                continue;
            }
            // Hex digits read as bytes: slicing the str could split a multi-byte character.
            let hex = |c: u8| (c as char).to_digit(16);
            if b[i + 1] == b'x' && i + 4 <= b.len() {
                if let (Some(h), Some(l)) = (hex(b[i + 2]), hex(b[i + 3])) {
                    out.push((h * 16 + l) as u8);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Write one field of a record body for the text log into `out` (numbers formatted in
/// place: a string per field cost an allocation for every field of every record).
fn field_text(out: &mut String, c: char, b: &[u8], last: bool) {
    let _ = match c {
        'b' => write!(out, "{}", b[0] as i8),
        'B' | 'M' => write!(out, "{}", b[0]),
        'h' => write!(out, "{}", i16::from_le_bytes(le(b))),
        'H' => write!(out, "{}", u16::from_le_bytes(le(b))),
        'i' => write!(out, "{}", i32::from_le_bytes(le(b))),
        'I' => write!(out, "{}", u32::from_le_bytes(le(b))),
        'q' => write!(out, "{}", i64::from_le_bytes(le(b))),
        'Q' => write!(out, "{}", u64::from_le_bytes(le(b))),
        'f' => {
            out.push_str(&f32_text(f32::from_le_bytes(le(b))));
            Ok(())
        }
        'd' => {
            out.push_str(&f64_text(f64::from_le_bytes(le(b))));
            Ok(())
        }
        'g' => write!(out, "{}", half::f16::from_le_bytes(le(b)).to_f32()),
        'c' => {
            out.push_str(&fixed(i16::from_le_bytes(le(b)) as i64, 2));
            Ok(())
        }
        'C' => {
            out.push_str(&fixed(u16::from_le_bytes(le(b)) as i64, 2));
            Ok(())
        }
        'e' => {
            out.push_str(&fixed(i32::from_le_bytes(le(b)) as i64, 2));
            Ok(())
        }
        'E' => {
            out.push_str(&fixed(u32::from_le_bytes(le(b)) as i64, 2));
            Ok(())
        }
        'L' => {
            out.push_str(&fixed(i32::from_le_bytes(le(b)) as i64, 7));
            Ok(())
        }
        'n' | 'N' | 'Z' => {
            out.push_str(&escape_str(b, last));
            Ok(())
        }
        'a' => {
            out.push('[');
            for k in 0..32 {
                if k > 0 {
                    out.push(' ');
                }
                let _ = write!(out, "{}", i16::from_le_bytes(le(&b[2 * k..])));
            }
            out.push(']');
            Ok(())
        }
        _ => Ok(()),
    };
}

/// Convert a binary log to text. Corrupt bytes are skipped.
pub fn bin_to_text(data: &[u8]) -> String {
    let mut out = Vec::with_capacity(data.len() * 3);
    bin_to_text_to(data, &mut out).expect("writing to memory");
    String::from_utf8(out).expect("text")
}

/// [`bin_to_text`], written to `out` as it goes, so a log of any size takes little memory.
/// Returns the number of records.
pub fn bin_to_text_to(data: &[u8], out: &mut impl std::io::Write) -> std::io::Result<usize> {
    let mut line = String::new();
    let mut n = 0;
    let mut result = Ok(());
    crate::scan_with(data, |pos, id, fmt| {
        if result.is_err() {
            return;
        }
        line.clear();
        record_text(&mut line, id, fmt, &data[pos + 3..pos + fmt.len]);
        n += 1;
        result = out.write_all(line.as_bytes());
    });
    result.map(|_| n)
}

/// One record as its line of a text log.
fn record_text(out: &mut String, id: u8, fmt: &Fmt, body: &[u8]) {
    out.push_str(&fmt.name);
    if id == FMT_ID {
        // FMT, Type, Length, Name, Format, Columns
        let _ = write!(
            out,
            ", {}, {}, {}, {}, {}",
            body[0],
            body[1],
            decode_str(&body[2..6]),
            decode_str(&body[6..22]),
            decode_str(&body[22..86])
        );
    } else {
        for (i, &c) in fmt.format.iter().enumerate() {
            let o = fmt.offsets[i];
            out.push_str(", ");
            let last = i + 1 == fmt.format.len();
            field_text(out, c, &body[o..o + type_size(c).unwrap()], last);
        }
    }
    out.push('\n');
}

fn put_str(out: &mut Vec<u8>, s: &str, n: usize) {
    put_bytes(out, s.as_bytes(), n)
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8], n: usize) {
    let mut b = b.to_vec();
    b.resize(n, 0);
    out.extend_from_slice(&b);
}

/// A finite number, as written: `NaN` and `inf` have no integer encoding.
fn finite(v: &str) -> Result<f64, String> {
    v.parse::<f64>().ok().filter(|f| f.is_finite()).ok_or_else(|| format!("bad number {v:?}"))
}

/// `x` as the field's integer type, or an error where `as` would wrap it to another value.
fn fit<T: TryFrom<i64>>(x: i64, v: &str) -> Result<T, String> {
    T::try_from(x).map_err(|_| format!("{v:?} out of range for its field"))
}

fn round_i(v: &str, scale: f64) -> Result<i64, String> {
    let f = (finite(v)? * scale).round();
    // `as` saturates: beyond i64 there is no value to keep.
    if f.abs() >= i64::MAX as f64 {
        return Err(format!("{v:?} out of range for its field"));
    }
    Ok(f as i64)
}

/// Encode one text value as the binary field type `c`.
pub(crate) fn encode_field(out: &mut Vec<u8>, c: char, v: &str) -> Result<(), String> {
    let pi = |v: &str| match v.parse::<i64>() {
        Ok(x) => Ok(x),
        Err(_) => round_i(v, 1.0).map_err(|_| format!("bad integer {v:?}")),
    };
    match c {
        'b' => out.push(fit::<i8>(pi(v)?, v)? as u8),
        'B' | 'M' => out.push(fit::<u8>(pi(v)?, v)?),
        'h' => out.extend(fit::<i16>(pi(v)?, v)?.to_le_bytes()),
        'H' => out.extend(fit::<u16>(pi(v)?, v)?.to_le_bytes()),
        'i' => out.extend(fit::<i32>(pi(v)?, v)?.to_le_bytes()),
        'I' => out.extend(fit::<u32>(pi(v)?, v)?.to_le_bytes()),
        'q' => out.extend(pi(v)?.to_le_bytes()),
        'Q' => out.extend(v.parse::<u64>().or_else(|_| pi(v).and_then(|x| fit::<u64>(x, v)))?.to_le_bytes()),
        'f' => out.extend(parse_f32(v)?.to_le_bytes()),
        'd' => out.extend(parse_f64(v)?.to_le_bytes()),
        'g' => out.extend(half::f16::from_f32(parse_f32(v)?).to_le_bytes()),
        'c' => out.extend(fit::<i16>(round_i(v, 100.0)?, v)?.to_le_bytes()),
        'C' => out.extend(fit::<u16>(round_i(v, 100.0)?, v)?.to_le_bytes()),
        'e' => out.extend(fit::<i32>(round_i(v, 100.0)?, v)?.to_le_bytes()),
        'E' => out.extend(fit::<u32>(round_i(v, 100.0)?, v)?.to_le_bytes()),
        'L' => out.extend(fit::<i32>(round_i(v, 1e7)?, v)?.to_le_bytes()),
        'n' => put_bytes(out, &unescape_str(v), 4),
        'N' => put_bytes(out, &unescape_str(v), 16),
        'Z' => put_bytes(out, &unescape_str(v), 64),
        'a' => {
            let inner = v.trim().trim_start_matches('[').trim_end_matches(']');
            let mut vals: Vec<i16> = inner
                .split([' ', ','])
                .filter(|s| !s.is_empty())
                .map(|s| pi(s).and_then(|x| fit::<i16>(x, s)))
                .collect::<Result<_, _>>()?;
            vals.resize(32, 0);
            for x in vals {
                out.extend(x.to_le_bytes());
            }
        }
        _ => return Err(format!("unsupported format char {c:?}")),
    }
    Ok(())
}

/// Convert a text log back to binary. Returns the bytes and the number of lines skipped.
pub fn text_to_bin(text: &str) -> Result<(Vec<u8>, usize), Error> {
    let mut fmts: HashMap<String, Fmt> = HashMap::new();
    let mut out = Vec::with_capacity(text.len() / 2);
    let mut bad = 0usize;
    let mut wrote_fmt_fmt = false;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        // A record with no fields is its name alone, as `bin_to_text` writes it.
        let (name, rest) = line.split_once(',').unwrap_or((line, ""));
        let name = name.trim();
        if name == "FMT" {
            let p: Vec<&str> = rest.splitn(5, ',').map(str::trim).collect();
            if p.len() < 4 {
                bad += 1;
                continue;
            }
            // A record is at most 255 bytes: its length is one byte in the binary FMT.
            let (Ok(id), Ok(len)) = (p[0].parse::<u8>(), p[1].parse::<u8>().map(usize::from)) else {
                bad += 1;
                continue;
            };
            let cols = p.get(4).copied().unwrap_or("");
            let Some(f) = Fmt::new(id, len, p[2], p[3], cols) else {
                bad += 1;
                continue;
            };
            // The binary FMT holds a name of 4 bytes, a format of 16 and columns of 64: a
            // longer one would be cut short, and its records read back as something else.
            if f.body_len() + 3 != len || p[2].len() > 4 || p[3].len() > 16 || cols.len() > 64 {
                bad += 1;
                continue;
            }
            // As the binary reader does: the first definition of a type (and of a name)
            // stands, and FMT itself only in its standard form. A repeat is fine; another
            // definition would make readers misread the records written with the first.
            if id == FMT_ID && (p[2] != "FMT" || p[3] != "BBnNZ" || len != FMT_LEN) {
                bad += 1;
                continue;
            }
            let same = |g: &Fmt| g.id == id && g.len == len && g.name == f.name && g.format == f.format;
            let earlier = fmts.get(&f.name).or_else(|| fmts.values().find(|g| g.id == id));
            if let Some(g) = earlier {
                if !same(g) {
                    bad += 1;
                }
                continue;
            }
            if id == FMT_ID && wrote_fmt_fmt {
                continue; // already written ahead of the first other definition
            }
            if !wrote_fmt_fmt && id != FMT_ID {
                // Text logs normally start with FMT's own definition; make sure it exists.
                write_fmt(&mut out, FMT_ID, FMT_LEN as u8, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
            }
            wrote_fmt_fmt = true;
            write_fmt(&mut out, id, len as u8, p[2], p[3], cols);
            fmts.insert(f.name.clone(), f);
            continue;
        }
        let Some(f) = fmts.get(name) else {
            bad += 1;
            continue;
        };
        let nf = f.format.len();
        let vals: Vec<&str> = if nf == 0 { Vec::new() } else { rest.splitn(nf, ',').collect() };
        // A field-less record with something after it isn't one.
        if vals.len() != nf || (nf == 0 && !rest.trim().is_empty()) {
            bad += 1;
            continue;
        }
        let start = out.len();
        out.extend([HEAD1, HEAD2, f.id]);
        let mut ok = true;
        for (&c, v) in f.format.iter().zip(&vals) {
            // Strings keep their spacing (minus the separator's space); numbers are trimmed.
            let v = if matches!(c, 'n' | 'N' | 'Z') {
                v.strip_prefix(' ').unwrap_or(v).trim_end_matches(['\r', '\n'])
            } else {
                v.trim()
            };
            if encode_field(&mut out, c, v).is_err() {
                ok = false;
                break;
            }
        }
        if !ok {
            out.truncate(start);
            bad += 1;
        }
    }
    if out.is_empty() {
        return Err(Error::Format("no records in text log".into()));
    }
    Ok((out, bad))
}

fn write_fmt(out: &mut Vec<u8>, id: u8, len: u8, name: &str, format: &str, cols: &str) {
    out.extend([HEAD1, HEAD2, FMT_ID, id, len]);
    put_str(out, name, 4);
    put_str(out, format, 16);
    put_str(out, cols, 64);
}

// ------------------------------------------------------------------ anonymization

/// What [`anonymize`] changed. The random offsets are deliberately not included.
#[derive(Debug, Default, Clone)]
pub struct AnonymizeReport {
    pub positions_moved: usize,
    pub altitudes_shifted: usize,
    pub params_changed: Vec<String>,
    pub records_dropped: usize,
    pub dropped_types: Vec<String>,
    /// Fields zeroed: coordinates whose name and units did not say lat or lon, and values
    /// that would give the place or the altitude away ([`GEOID_FIELDS`], ground pressures).
    pub zeroed_fields: Vec<String>,
    /// Every field that holds a moved latitude or longitude (`MSG.Field`), in log order.
    pub moved_fields: Vec<String>,
    /// Fields and parameters that named the vehicle, its hardware or its network: cleared.
    pub ids_cleared: Vec<String>,
}

/// Raw GNSS receiver data (pseudoranges etc.; `SBRH` and `SBRM` are Swift's) would reveal the
/// true position; ADS-B and AIS records identify nearby aircraft and vessels (ICAO address,
/// MMSI), which flight and ship tracking services can place. `FILE` holds copies of the
/// vehicle's files: `@SYS/storage.bin` has the mission, fence and rally points, every
/// parameter and the MAVLink signing key, and others are the user's own scripts.
const DROP: &[&str] = &["GRAW", "GRXH", "GRXS", "SBRH", "SBRM", "ADSB", "FILE"];

/// Fields that name hardware or a person: a DroneCAN node's unique ID, and the file names
/// of the user's scripts.
const ID_FIELDS: &[(&str, &str)] = &[("CAND", "UID1"), ("CAND", "UID2"), ("SCR", "Name")];

/// Whether a parameter names the vehicle, a battery or a network: serial numbers
/// (`BRD_SERIAL_NUM`, `BATTn_SERIAL_NUM`), the aircraft's ICAO address, and each byte of an
/// IP or MAC address (`NET_IPADDR0`; the default MAC comes from the board's unique ID).
/// Device IDs (`COMPASS_DEV_ID`, `INS_ACC_ID`) stay: they hold a bus, an address and a chip
/// type, the same on every board of a model.
fn param_is_id(name: &str) -> bool {
    let byte_of = name.trim_end_matches(|c: char| c.is_ascii_digit());
    name.ends_with("_SERIAL_NUM")
        || name.starts_with("ADSB_ICAO_")
        || (byte_of != name && ["_IP", "_IPADDR", "_GWADDR", "_MACADDR"].iter().any(|e| byte_of.ends_with(e)))
}

/// Overwrite the board's unique ID in a text message with zeros, as ArduPilot writes it at
/// the start of a log (`Util::get_system_id`): after the board's name, 24 hex digits in
/// three groups (ChibiOS) or a MAC address in six (ESP32); or 32 hex digits alone, the
/// computer's machine-id (Linux, SITL). Returns whether there was one.
fn clear_board_id(text: &mut [u8]) -> bool {
    let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    let mut words: Vec<std::ops::Range<usize>> = Vec::new();
    let mut at = 0;
    for w in text[..end].split(|b| *b == b' ') {
        if !w.is_empty() {
            words.push(at..at + w.len());
        }
        at += w.len() + 1;
    }
    let hex = |w: &std::ops::Range<usize>| text[w.clone()].iter().all(u8::is_ascii_hexdigit);
    let mut found: Vec<std::ops::Range<usize>> = Vec::new();
    // The last group can be a digit short: the firmware cuts the text at 49 characters.
    for run in words.chunk_by(|a, b| [a, b].iter().all(|w| w.len() >= 7 && hex(w))) {
        if run.iter().all(|w| w.len() >= 7 && hex(w)) && run.iter().map(|w| w.len()).sum::<usize>() >= 20 {
            found.extend(run.iter().cloned());
        }
    }
    if let Some(mac) = words.len().checked_sub(6).filter(|&n| n > 0).map(|n| &words[n..]) {
        if mac.iter().all(|w| w.len() <= 2 && hex(w)) {
            found.extend(mac.iter().cloned());
        }
    }
    for w in &found {
        text[w.clone()].fill(b'0');
    }
    !found.is_empty()
}

/// Whether records of type `f` are left out of an anonymized log: those above, and
/// Strake's notes (`ZSKN`; `ZSKK`, which names the flight; `ZSKV`, views), which can name places and
/// people (an anonymized log gets only those its caller adds back). Notes are known by
/// their fields too, as everywhere: a Lua script's message of the same name is anonymized
/// as any other.
fn dropped(f: &Fmt) -> bool {
    DROP.contains(&f.name.as_str()) || f.name.starts_with("AIS") || crate::notes::is_strake_type(&f.name, &f.columns)
}

/// Absolute (AMSL) altitude fields, shifted in records that hold a position: the
/// position's own altitude, a camera's GPS altitude, and the terrain height under it.
/// `HAlt` is the home altitude in the replay message RFRN.
const ALT_NAMES: &[&str] = &["Alt", "AltMSL", "GPSAlt", "TerrH", "HAlt"];

/// Absolute altitudes in records that hold no position: (message, field, the field with the
/// same altitude above the ground). The barometer's (`BARO.AltAMSL`) equals `Alt` until the
/// field elevation is known: it isn't absolute then, and shifting it would publish the
/// offset. `OH` is the EKF origin's height.
const LONE_ALTS: &[(&str, &str, Option<&str>)] =
    &[("BARO", "AltAMSL", Some("Alt")), ("XKF1", "OH", None), ("NKF1", "OH", None)];

/// Fields that give the geoid's height above the ellipsoid, zeroed: it depends only on the
/// place, and a receiver works it out from a table to the millimeter, which leaves a narrow
/// band of the Earth. `Und` is that height; `AEl`, the GPS height above the ellipsoid that
/// replaced it, is it once `GPS.Alt` is subtracted, however far both are shifted. So are the
/// altitudes external navigation units measure from the ellipsoid: Aeron's, Trimble's
/// (beside `GSLH.AltMSL`) and VectorNav's.
const GEOID_FIELDS: &[(&str, &str)] =
    &[("GPA", "Und"), ("GPA", "AEl"), ("AERN", "Alt"), ("GSN1", "Alt"), ("VNKF", "Alt")];

fn gives_geoid(msg: &str, field: &str) -> bool {
    GEOID_FIELDS.contains(&(msg, field))
}

/// Whether a parameter holds the pressure at the ground (`BARO1_GND_PRESS`, older firmware's
/// `GND_ABS_PRESS`). ArduPilot reduces it to sea level by the field elevation, so with
/// `BARO.Press` it gives the true altitude, and the altitude offset with it.
fn param_is_ground_pressure(name: &str) -> bool {
    name.starts_with("GND_ABS_PRESS") || (name.starts_with("BARO") && name.ends_with("_GND_PRESS"))
}

/// One of [`LONE_ALTS`] in a format.
#[derive(Clone, Copy)]
struct LoneAlt {
    field: usize,
    /// `None`: an encoding not mapped, zeroed.
    enc: Option<Enc>,
    /// The altitude above the ground, and its encoding.
    above_ground: Option<(usize, Enc)>,
}

fn lone_alts(f: &Fmt) -> Vec<LoneAlt> {
    let col = |n: &str| f.columns.iter().position(|c| c == n);
    let enc = |i: usize| match f.format[i] {
        'f' => Some(Enc::F32),
        'd' => Some(Enc::F64),
        'e' => Some(Enc::Cm),
        _ => None,
    };
    LONE_ALTS
        .iter()
        .filter(|(msg, ..)| *msg == f.name)
        .filter_map(|(_, name, ground)| {
            let field = col(name)?;
            let above_ground = ground.and_then(col).and_then(|i| Some((i, enc(i)?)));
            Some(LoneAlt { field, enc: enc(field), above_ground })
        })
        .collect()
}

/// Zero the digits of an absolute altitude in a text message the firmware writes
/// (`Field Elevation Set: 584m`, Plane's `Pullup … alt 612.3m AMSL` and `Loiter to alt was
/// stuck at 612`). Returns whether there was one.
fn clear_text_altitude(text: &mut [u8]) -> bool {
    let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    let find = |what: &[u8]| text[..end].windows(what.len()).position(|w| w == what).map(|i| i + what.len());
    let at = find(b"Field Elevation Set: ")
        .or_else(|| find(b"Loiter to alt was stuck at "))
        .or_else(|| find(b"AMSL").and_then(|_| find(b" alt ")));
    let Some(at) = at else { return false };
    let mut any = false;
    for b in text[at..end].iter_mut().take_while(|b| b.is_ascii_digit() || matches!(b, b'-' | b'.')) {
        // (the sign too: a place below sea level)
        if *b != b'.' {
            any |= *b != b'0';
            *b = b'0';
        }
    }
    any
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Enc {
    /// int32 degrees * 1e7 (format `L`, or `i` named Lat/Lng)
    E7,
    F32,
    F64,
    /// degrees * 1e7 in a float (`GUIP`)
    F32E7,
    /// int32 centimeters (format `e`, or `i` / `I` with a 1e-2 multiplier)
    Cm,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum K {
    Lat(Enc),
    Lon(Enc),
    /// A coordinate field that can't be mapped: zeroed, all its bytes.
    Zero,
    Alt(Enc),
    /// An altitude that is absolute where this field (a `Location::AltFrame`) is 0.
    AltIn(Enc, usize),
}

/// Some(true) = latitude, Some(false) = longitude, from a field name such as
/// Lat, Lng, DLat, OALng, DLt, OLg, TLat.
fn coord_axis(name: &str) -> Option<bool> {
    let n = name.to_ascii_lowercase();
    if n.contains("lat") || n.ends_with("lt") {
        Some(true)
    } else if n.contains("lng") || n.contains("lon") || n.ends_with("lg") {
        Some(false)
    } else {
        None
    }
}

/// Non-`L` numeric fields are only treated as coordinates with an unambiguous name:
/// ending in lat / lng / lon, or latitude / longitude (Lat, OALat, HomeLat, Longitude).
fn strict_coord_axis(name: &str) -> Option<bool> {
    let n = name.to_ascii_lowercase();
    if n.len() > 16 {
        return None;
    }
    if n.ends_with("lat") || n.ends_with("latitude") {
        Some(true)
    } else if n.ends_with("lng") || n.ends_with("lon") || n.ends_with("longitude") {
        Some(false)
    } else {
        None
    }
}

/// `MAVC` (a MAVLink command the vehicle handled) holds a position only for some commands,
/// and says so by its frame or its command, not by its field names: the fields of each.
#[derive(Clone, Copy, Debug)]
struct Mavc {
    fr: usize,
    cmd: usize,
    wl: usize,
    p3: usize,
    p4: usize,
    x: usize,
    y: usize,
    z: usize,
}

impl Mavc {
    fn of(f: &Fmt) -> Option<Mavc> {
        if f.name != "MAVC" {
            return None;
        }
        let col = |n: &str| f.columns.iter().position(|c| c == n);
        let m = Mavc {
            fr: col("Fr")?,
            cmd: col("Cmd")?,
            wl: col("WL")?,
            p3: col("P3")?,
            p4: col("P4")?,
            x: col("X")?,
            y: col("Y")?,
            z: col("Z")?,
        };
        // The layout ArduPilot writes (QIBIBBHffffiifBB): X and Y int32 degrees * 1e7.
        let fmt = |i: usize| f.format[i];
        (fmt(m.x) == 'i' && fmt(m.y) == 'i' && fmt(m.z) == 'f' && fmt(m.p3) == 'f' && fmt(m.p4) == 'f').then_some(m)
    }

    /// This record's position fields, as for any other record (see [`plan_for`]).
    fn plan(&self, f: &Fmt, body: &[u8]) -> Vec<(usize, K)> {
        let num = |i: usize| crate::decode_num(f.format[i], body, f.offsets[i]);
        let (frame, cmd, long) = (num(self.fr) as i64, num(self.cmd) as i64, num(self.wl) != 0.0);
        // A COMMAND_LONG is logged in MAV_FRAME_GLOBAL_RELATIVE_ALT whatever it holds, its
        // params 5 and 6 as degrees * 1e7 only for the commands that hold a position
        // (GCS_MAVLINK::command_long_stores_location); its altitude is absolute for those
        // that take one (DO_SET_HOME, DO_SET_GLOBAL_ORIGIN, EXTERNAL_POSITION_ESTIMATE). A
        // COMMAND_INT holds a position in X and Y in the global frames.
        let (located, abs_alt) = if long {
            (matches!(cmd, 179 | 192 | 195 | 201 | 611 | 43003), matches!(cmd, 179 | 611 | 43003))
        } else {
            (matches!(frame, 0 | 3 | 5 | 6 | 10 | 11), matches!(frame, 0 | 5))
        };
        let mut p = Vec::new();
        // MAV_CMD_FIXED_MAG_CAL_YAW: latitude and longitude in degrees in params 3 and 4.
        if cmd == 42006 {
            p.extend([(self.p3, K::Lat(Enc::F32)), (self.p4, K::Lon(Enc::F32))]);
        }
        if located {
            p.extend([(self.x, K::Lat(Enc::E7)), (self.y, K::Lon(Enc::E7))]);
            if abs_alt {
                p.push((self.z, K::Alt(Enc::F32)));
            }
        }
        p
    }
}

/// `GUIP` (a guided mode target) says it holds meters, but its position is a latitude and
/// longitude (degrees * 1e7, as floats) for a target given as a place (Rover's waypoints,
/// Copter's when flown by its waypoint controller) and meters from the EKF origin, or a
/// heading, otherwise. `Type` differs between vehicles and versions, so the values tell.
#[derive(Clone, Copy, Debug)]
struct Guip {
    x: usize,
    y: usize,
    z: usize,
    terrain: Option<usize>,
}

impl Guip {
    fn of(f: &Fmt) -> Option<Guip> {
        if f.name != "GUIP" {
            return None;
        }
        let col = |n: &str| f.columns.iter().position(|c| c == n);
        let g = Guip { x: col("pX")?, y: col("pY")?, z: col("pZ")?, terrain: col("Terrain") };
        [g.x, g.y, g.z].iter().all(|&i| f.format[i] == 'f').then_some(g)
    }

    fn plan(&self, f: &Fmt, body: &[u8]) -> Vec<(usize, K)> {
        let num = |i: usize| crate::decode_num(f.format[i], body, f.offsets[i]);
        // 1e7 is one degree, or 10,000 km (100 km in older versions' centimeters): only a
        // place within a degree of both the equator and the prime meridian, at sea, passes
        // for meters.
        let (x, y) = (num(self.x).abs(), num(self.y).abs());
        if !(x.max(y) >= 1e7 && x <= 90e7 && y <= 180e7) {
            return Vec::new();
        }
        let mut p = vec![(self.x, K::Lat(Enc::F32E7)), (self.y, K::Lon(Enc::F32E7))];
        // Nothing says what its altitude is above, but for one above the terrain.
        if num(self.z) != 0.0 && !self.terrain.is_some_and(|i| num(i) != 0.0) {
            p.push((self.z, K::Zero));
        }
        p
    }
}

/// A message whose fields are a position only in some records.
#[derive(Clone, Copy, Debug)]
enum ByRecord {
    Mavc(Mavc),
    Guip(Guip),
}

impl ByRecord {
    fn of(f: &Fmt) -> Option<ByRecord> {
        Mavc::of(f).map(ByRecord::Mavc).or_else(|| Guip::of(f).map(ByRecord::Guip))
    }

    /// This record's fields to change.
    fn plan(&self, f: &Fmt, body: &[u8]) -> Vec<(usize, K)> {
        match self {
            ByRecord::Mavc(m) => m.plan(f, body),
            ByRecord::Guip(g) => g.plan(f, body),
        }
    }
}

/// Lat and lon fields of a plan, in order: they pair up in order (Lat with Lng, OLat with OLng).
type Coords = Vec<(usize, Enc)>;
fn coords_of(plan: &[(usize, K)]) -> (Coords, Coords) {
    let pick = |want_lat: bool| -> Coords {
        plan.iter()
            .filter_map(|&(i, k)| match k {
                K::Lat(e) if want_lat => Some((i, e)),
                K::Lon(e) if !want_lat => Some((i, e)),
                _ => None,
            })
            .collect()
    };
    (pick(true), pick(false))
}

/// Whether a parameter holds a latitude or a longitude, by its name: (lat, lon).
/// ADSB_OFFSET_LAT / _LON are antenna offsets (an enum), not positions.
fn param_coord_axis(name: &str) -> (bool, bool) {
    if name.starts_with("ADSB_OFFSET_") {
        return (false, false);
    }
    let lat = name.ends_with("_LAT") || name.ends_with("_LATITUDE");
    let lon = name.ends_with("_LON") || name.ends_with("_LNG") || name.ends_with("_LONGITUDE");
    (lat, lon)
}

/// Parameters holding an absolute (AMSL) altitude: a location parameter pair's, and the
/// field's.
const PARAM_ALTS: &[&str] = &["SIM_OPOS_ALT", "AHRS_ORIGIN_ALT", "BCN_ALT", "BARO_FIELD_ELV"];

fn near(mult: Option<f64>, m: f64) -> bool {
    mult.is_some_and(|x| (x - m).abs() < m * 1e-6)
}

/// A coordinate field by its FMTU units (`deglatitude` / `deglongitude`), whatever its
/// name: its encoding from its format and multiplier, or zeroed if it is neither
/// degrees * 1e7 in an integer nor degrees in a float. Any numeric format is zeroed
/// rather than left: a coordinate in an encoding not mapped here would otherwise be
/// published as logged.
fn unit_coord(c: char, unit: Option<&str>, mult: Option<f64>) -> Option<K> {
    let lat = match unit? {
        "deglatitude" => true,
        "deglongitude" => false,
        _ => return None,
    };
    let unscaled = mult.is_none_or(|m| m == 0.0 || m == 1.0);
    let e = match c {
        'L' => Enc::E7,
        // The replay messages (RFRN, RSO2, RSO3, RSLL) log int32 degrees * 1e7 as `I`.
        'i' | 'I' if near(mult, 1e-7) => Enc::E7,
        'f' if unscaled => Enc::F32,
        'd' if unscaled => Enc::F64,
        'n' | 'N' | 'Z' => return None,
        _ => return Some(K::Zero),
    };
    Some(if lat { K::Lat(e) } else { K::Lon(e) })
}

fn plan_for(
    f: &Fmt,
    unit: impl Fn(usize) -> Option<String>,
    mult: impl Fn(usize) -> Option<f64>,
) -> (Vec<(usize, K)>, Option<usize>) {
    let mut p = Vec::new();
    for (i, (&c, n)) in f.format.iter().zip(&f.columns).enumerate() {
        let by_unit = unit_coord(c, unit(i).as_deref(), mult(i));
        let k = by_unit.or_else(|| match c {
            'L' => Some(match coord_axis(n) {
                Some(true) => K::Lat(Enc::E7),
                Some(false) => K::Lon(Enc::E7),
                None => K::Zero,
            }),
            'i' | 'f' | 'd' => strict_coord_axis(n).map(|lat| {
                let e = match c {
                    'i' => Enc::E7,
                    'f' => Enc::F32,
                    _ => Enc::F64,
                };
                if lat {
                    K::Lat(e)
                } else {
                    K::Lon(e)
                }
            }),
            _ => None,
        });
        if let Some(k) = k {
            p.push((i, k));
        }
    }
    let col = |n: &str| f.columns.iter().position(|c| c == n);
    let frame = col("Frame");
    // Altitudes in centimeters that their name or multiplier doesn't give away: the beacons'
    // origin, and the vehicle a follower tracks (absolute, or in the frame FrmE says).
    for (msg, name) in [("RBCH", "OAlt"), ("FOLL", "AltE")] {
        if let Some(i) = col(name).filter(|&i| f.name == msg && f.format[i] == 'i') {
            p.push((i, col("FrmE").map_or(K::Alt(Enc::Cm), |fr| K::AltIn(Enc::Cm, fr))));
        }
    }
    if p.iter().any(|(_, k)| matches!(k, K::Lat(_))) {
        for (i, (&c, n)) in f.format.iter().zip(&f.columns).enumerate() {
            let enc = match c {
                'f' => Enc::F32,
                'd' => Enc::F64,
                'e' => Enc::Cm,
                // int32 centimeters with a 1e-2 multiplier (the replay messages, as `I`)
                'i' | 'I' if near(mult(i), 1e-2) => Enc::Cm,
                _ => continue,
            };
            if ALT_NAMES.contains(&n.as_str())
                && !gives_geoid(&f.name, n)
                && unit(i).as_deref().is_none_or(|u| u == "m")
            {
                p.push((i, K::Alt(enc)));
            }
        }
    }
    (p, frame)
}

fn read_coord(body: &[u8], o: usize, e: Enc) -> f64 {
    match e {
        Enc::E7 => i32::from_le_bytes(le(&body[o..])) as f64 * 1e-7,
        Enc::F32 => f32::from_le_bytes(le(&body[o..])) as f64,
        Enc::F64 => f64::from_le_bytes(le(&body[o..])),
        Enc::F32E7 => f32::from_le_bytes(le(&body[o..])) as f64 * 1e-7,
        Enc::Cm => i32::from_le_bytes(le(&body[o..])) as f64 * 0.01,
    }
}

fn write_val(body: &mut [u8], o: usize, e: Enc, v: f64) {
    match e {
        Enc::E7 => body[o..o + 4]
            .copy_from_slice(&((v * 1e7).round().clamp(i32::MIN as f64, i32::MAX as f64) as i32).to_le_bytes()),
        Enc::F32 => body[o..o + 4].copy_from_slice(&(v as f32).to_le_bytes()),
        Enc::F64 => body[o..o + 8].copy_from_slice(&v.to_le_bytes()),
        Enc::F32E7 => body[o..o + 4].copy_from_slice(&((v * 1e7) as f32).to_le_bytes()),
        Enc::Cm => body[o..o + 4]
            .copy_from_slice(&((v * 100.0).round().clamp(i32::MIN as f64, i32::MAX as f64) as i32).to_le_bytes()),
    }
}

/// Move every position in a binary log to a random location, preserving distances
/// and track shape, and clear what names the vehicle or its owner. `new_origin` is
/// (lat, lon) in degrees for the log's median position, `alt_offset` in meters is added to
/// absolute altitudes. Pass random values (see [`random_origin`]) and do not store them, so
/// the shift cannot be undone.
pub fn anonymize(data: &[u8], new_origin: (f64, f64), alt_offset: f64) -> Result<(Vec<u8>, AnonymizeReport), Error> {
    let mut out = Vec::with_capacity(data.len());
    let rep = anonymize_to(data, new_origin, alt_offset, &mut out)?;
    Ok((out, rep))
}

/// [`anonymize`], written to `out` as it goes.
///
/// Three passes over the records (formats and units, the median position, the copy),
/// holding only the positions the median is taken from: with `data` mapped, a large log
/// takes little memory.
pub fn anonymize_to(
    data: &[u8],
    new_origin: (f64, f64),
    alt_offset: f64,
    out: &mut impl std::io::Write,
) -> Result<AnonymizeReport, Error> {
    let (nlat0, nlon0) = new_origin;
    if !(nlat0.is_finite() && nlon0.is_finite() && alt_offset.is_finite()) {
        return Err(Error::Format("the new origin and altitude offset must be finite numbers".into()));
    }
    // Away from the poles, where the longitude scale would blow up.
    let nlat0 = nlat0.clamp(-85.0, 85.0);
    // Pass 1: every type's format and units, wherever in the log they are.
    let mut any = false;
    let (fmts, meta, ..) = scan_with(data, |_, _, _| any = true);
    if !any {
        return Err(Error::Format("no DataFlash records found".into()));
    }
    let mut rep = AnonymizeReport::default();
    // Per message id: the fields to change, and the frame field (for CMD altitudes).
    type Plan = (Vec<(usize, K)>, Option<usize>);
    let mut plans: Vec<Plan> = vec![(Vec::new(), None); 256];
    for f in fmts.iter().flatten() {
        let plan = plan_for(f, |i| meta.unit(f, i), |i| meta.mult(f, i));
        for (i, k) in &plan.0 {
            if *k == K::Zero {
                rep.zeroed_fields.push(format!("{}.{}", f.name, f.columns[*i]));
            }
        }
        plans[f.id as usize] = plan;
    }

    // Pass 2, the reference origin: median of logged positions, robust to pre-fix glitches.
    // Positions with a 3D fix if there are any, otherwise any valid ones (`fixed`: which of
    // the two these are).
    let (mut lats, mut lons) = (Vec::new(), Vec::new());
    let mut fixed = false;
    scan_with(data, |pos, id, f| {
        let plan = &plans[id as usize].0;
        let body = &data[pos + 3..pos + f.len];
        let lat = plan.iter().find_map(|(i, k)| if let K::Lat(e) = k { Some((*i, *e)) } else { None });
        let lon = plan.iter().find_map(|(i, k)| if let K::Lon(e) = k { Some((*i, *e)) } else { None });
        if let (Some((la, le_)), Some((lo, lo_e))) = (lat, lon) {
            let a = read_coord(body, f.offsets[la], le_);
            let b = read_coord(body, f.offsets[lo], lo_e);
            if (a == 0.0 && b == 0.0) || !(a.abs() <= 90.0 && b.abs() <= 180.0) {
                return; // unset (0, 0), or not a position (NaN, out of range)
            }
            // GPS records without a 3D fix can carry stale positions from elsewhere.
            let status = f.columns.iter().position(|c| c == "Status");
            let fix = !status.is_some_and(|si| crate::decode_num(f.format[si], body, f.offsets[si]) < 3.0);
            if fix && !fixed {
                fixed = true;
                lats.clear();
                lons.clear();
            }
            if fix == fixed {
                lats.push(a);
                lons.push(b);
            }
        }
    });
    let median = |mut v: Vec<f64>| {
        let mid = v.len() / 2;
        (!v.is_empty()).then(|| *v.select_nth_unstable_by(mid, f64::total_cmp).1)
    };
    let (lat0, lon0) = median(lats).zip(median(lons)).unwrap_or((0.0, 0.0));
    let k_lon = lat0.to_radians().cos() / nlat0.to_radians().cos();
    let map_lat = |v: f64| (v - lat0 + nlat0).clamp(-89.9, 89.9);
    // O(1) for every finite input (a loop never ends once |x| is so large that x - 360 == x).
    let wrap = |x: f64| (x + 180.0).rem_euclid(360.0) - 180.0;
    let map_lon = |v: f64| wrap(nlon0 + wrap(v - lon0) * k_lon);

    // Per message id: its lat and lon fields, in order.
    let coords: Vec<(Coords, Coords)> = plans.iter().map(|(plan, _)| coords_of(plan)).collect();
    // Per message id: the messages whose positions are planned record by record, and the
    // absolute altitudes logged without a position.
    let mut by_record: Vec<Option<ByRecord>> = vec![None; 256];
    let mut lone: Vec<Vec<LoneAlt>> = vec![Vec::new(); 256];
    for f in fmts.iter().flatten() {
        by_record[f.id as usize] = ByRecord::of(f);
        lone[f.id as usize] = lone_alts(f);
    }
    // Per message id: the fields that name hardware or a person, cleared whole.
    let mut id_fields: Vec<Vec<usize>> = vec![Vec::new(); 256];
    for f in fmts.iter().flatten() {
        let named = |c: &String| ID_FIELDS.contains(&(f.name.as_str(), c.as_str()));
        id_fields[f.id as usize] = (0..f.columns.len()).filter(|&i| named(&f.columns[i])).collect();
    }
    // Per message id: the fields that give the geoid height.
    let mut geoid_fields: Vec<Vec<usize>> = vec![Vec::new(); 256];
    for f in fmts.iter().flatten() {
        geoid_fields[f.id as usize] = (0..f.columns.len()).filter(|&i| gives_geoid(&f.name, &f.columns[i])).collect();
    }
    fn note(list: &mut Vec<String>, name: String) {
        if !list.contains(&name) {
            list.push(name);
        }
    }
    let mut skip: Vec<usize> = Vec::new();
    let mut moved_mask = vec![0u16; 256];
    let drop: Vec<bool> = fmts.iter().map(|f| f.as_ref().is_some_and(dropped)).collect();
    rep.dropped_types = fmts.iter().flatten().filter(|f| drop[f.id as usize]).map(|f| f.name.clone()).collect();
    let mut records_dropped = 0;
    // One record's body, changed in place.
    let mut change = |id: u8, f: &Fmt, body: &mut [u8]| {
        let (plan, frame) = &plans[id as usize];
        // Mission-style records: only absolute frames (MAV_FRAME_GLOBAL / _INT) carry AMSL altitude.
        let abs_alt =
            frame.is_none_or(|fi| matches!(crate::decode_num(f.format[fi], body, f.offsets[fi]) as i64, 0 | 5));
        let own = by_record[id as usize].map(|m| {
            let p = m.plan(f, body);
            let c = coords_of(&p);
            (p, c)
        });
        let (plan, (lat_f, lon_f)) = match &own {
            Some((p, c)) => (p, c),
            None => (plan, &coords[id as usize]),
        };
        // An unset position is (0, 0); one coordinate alone at 0 (the equator, or the
        // prime meridian) is a real position and moves with its partner.
        let unset = |fields: &[(usize, Enc)], k: usize| {
            fields.get(k).is_none_or(|&(i, e)| {
                let v = read_coord(body, f.offsets[i], e);
                v == 0.0 || !v.is_finite()
            })
        };
        let pairs = lat_f.len().max(lon_f.len());
        skip.clear();
        let mut unset_pairs = 0;
        for k in (0..pairs).filter(|&k| unset(lat_f, k) && unset(lon_f, k)) {
            unset_pairs += 1;
            skip.extend([lat_f.get(k).map(|x| x.0), lon_f.get(k).map(|x| x.0)].into_iter().flatten());
        }
        // Altitudes are shifted only alongside a position: a command without one (a
        // speed change, a servo) has 0 there, and shifting it would publish the offset.
        let has_position = unset_pairs < pairs;
        let mut moved = false;
        for &(i, k) in plan.iter() {
            let o = f.offsets[i];
            match k {
                K::Lat(e) | K::Lon(e) => {
                    let v = read_coord(body, o, e);
                    if skip.contains(&i) || !v.is_finite() {
                        continue; // unset position: leave as is
                    }
                    let nv = if matches!(k, K::Lat(_)) { map_lat(v) } else { map_lon(v) };
                    write_val(body, o, e, nv);
                    moved = true;
                    // A format holds at most 16 fields (its 16-byte format string).
                    let bit = 1u16 << (i & 15);
                    if moved_mask[id as usize] & bit == 0 {
                        moved_mask[id as usize] |= bit;
                        rep.moved_fields.push(format!("{}.{}", f.name, f.columns[i]));
                    }
                }
                K::Zero => {
                    body[o..o + type_size(f.format[i]).unwrap_or(0)].fill(0);
                    note(&mut rep.zeroed_fields, format!("{}.{}", f.name, f.columns[i]));
                }
                K::Alt(e) | K::AltIn(e, _) => {
                    let v = read_coord(body, o, e);
                    let abs_alt = match k {
                        K::AltIn(_, fr) => crate::decode_num(f.format[fr], body, f.offsets[fr]) == 0.0,
                        _ => abs_alt,
                    };
                    if abs_alt && has_position && v.is_finite() {
                        write_val(body, o, e, v + alt_offset);
                        rep.altitudes_shifted += 1;
                    }
                }
            }
        }
        if moved {
            rep.positions_moved += 1;
        }
        for l in &lone[id as usize] {
            let o = f.offsets[l.field];
            let Some(e) = l.enc else {
                body[o..o + type_size(f.format[l.field]).unwrap_or(0)].fill(0);
                note(&mut rep.zeroed_fields, format!("{}.{}", f.name, f.columns[l.field]));
                continue;
            };
            let v = read_coord(body, o, e);
            // Unset (0) stays 0: shifted, it would publish the offset.
            let unset = !v.is_finite() || v == 0.0;
            let relative = l.above_ground.is_some_and(|(i, e)| (read_coord(body, f.offsets[i], e) - v).abs() < 0.01);
            if !unset && !relative {
                write_val(body, o, e, v + alt_offset);
                rep.altitudes_shifted += 1;
            }
        }
        for &i in &geoid_fields[id as usize] {
            let o = f.offsets[i];
            body[o..o + type_size(f.format[i]).unwrap_or(0)].fill(0);
            note(&mut rep.zeroed_fields, format!("{}.{}", f.name, f.columns[i]));
        }
        for &i in &id_fields[id as usize] {
            let o = f.offsets[i];
            body[o..o + type_size(f.format[i]).unwrap_or(0)].fill(0);
            note(&mut rep.ids_cleared, format!("{}.{}", f.name, f.columns[i]));
        }
        if f.name == "MSG" {
            for (i, &c) in f.format.iter().enumerate().filter(|(_, c)| crate::is_str(**c)) {
                let o = f.offsets[i];
                if clear_board_id(&mut body[o..o + type_size(c).unwrap_or(0)]) {
                    note(&mut rep.ids_cleared, format!("{}.{} (board ID)", f.name, f.columns[i]));
                }
                if clear_text_altitude(&mut body[o..o + type_size(c).unwrap_or(0)]) {
                    note(&mut rep.zeroed_fields, format!("{}.{} (altitude)", f.name, f.columns[i]));
                }
            }
        }
        // Location-valued parameters: *_LAT / *_LON / *_LNG (SIM_OPOS_LAT, AHRS_ORIGIN_LON),
        // BCN_LATITUDE / BCN_LONGITUDE, and the absolute altitudes that go with them.
        if f.name == "PARM" {
            let (Some(ni), Some(vi)) =
                (f.columns.iter().position(|c| c == "Name"), f.columns.iter().position(|c| c == "Value"))
            else {
                return;
            };
            if f.format[vi] != 'f' {
                return;
            }
            let nm = decode_str(&body[f.offsets[ni]..f.offsets[ni] + type_size(f.format[ni]).unwrap()]);
            if param_is_id(&nm) {
                // The default too: a MAC address's comes from the board's unique ID. An
                // unset one (0, or -1 for a battery) stays as it is.
                for (i, _) in f.columns.iter().enumerate().filter(|(i, c)| *i == vi || *c == "Default") {
                    let o = f.offsets[i];
                    if f.format[i] == 'f' && !matches!(f32::from_le_bytes(le(&body[o..])), 0.0 | -1.0) {
                        body[o..o + 4].fill(0);
                        note(&mut rep.ids_cleared, nm.clone());
                    }
                }
                return;
            }
            if param_is_ground_pressure(&nm) {
                let o = f.offsets[vi];
                if f32::from_le_bytes(le(&body[o..])) != 0.0 {
                    body[o..o + 4].fill(0);
                    note(&mut rep.zeroed_fields, nm);
                }
                return;
            }
            let (lat, lon) = param_coord_axis(&nm);
            // Unset (0) stays 0, or the shift itself would be written: as for positions.
            let o = f.offsets[vi];
            let v = f32::from_le_bytes(le(&body[o..])) as f64;
            let nv = if !v.is_finite() || v == 0.0 {
                None
            } else if lat {
                Some(map_lat(v))
            } else if lon {
                Some(map_lon(v))
            } else if PARAM_ALTS.contains(&nm.as_str()) {
                Some(v + alt_offset)
            } else {
                None
            };
            // Only the value: a default is a public firmware constant, so its shifted copy
            // would give the shift away (default minus default moved).
            let changed = nv.is_some();
            if let Some(nv) = nv {
                body[o..o + 4].copy_from_slice(&(nv as f32).to_le_bytes());
            }
            if changed && !rep.params_changed.contains(&nm) {
                rep.params_changed.push(nm);
            }
        }
    };
    // Pass 3: copy each record, changed. Bytes that are no record are left out.
    let mut rec: Vec<u8> = Vec::new();
    let mut failed: Option<std::io::Error> = None;
    scan_with(data, |pos, id, f| {
        if failed.is_some() {
            return;
        }
        if drop[id as usize] {
            records_dropped += 1;
            return;
        }
        rec.clear();
        rec.extend_from_slice(&data[pos..pos + f.len]);
        // A dropped type's definition goes too: nothing says the log ever held it.
        if id == FMT_ID && drop[rec[3] as usize] {
            return;
        }
        change(id, f, &mut rec[3..]);
        failed = out.write_all(&rec).err();
    });
    if let Some(e) = failed {
        return Err(e.into());
    }
    rep.records_dropped = records_dropped;
    Ok(rep)
}

/// A random origin (lat in ±55°, lon in ±180°) and altitude offset (±400 m) from OS entropy.
pub fn random_origin() -> ((f64, f64), f64) {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).expect("OS random source");
    let u = |i: usize| u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap()) as f64 / u64::MAX as f64;
    ((u(0) * 110.0 - 55.0, u(1) * 360.0 - 180.0), u(2) * 800.0 - 400.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescape_keeps_non_ascii_after_backslash_x() {
        assert_eq!(unescape_str(r"a\x41\\"), b"aA\\");
        assert_eq!(unescape_str("\\x\u{20ac}1"), "\\x\u{20ac}1".as_bytes());
        assert_eq!(unescape_str("\\xa\u{e9}"), "\\xa\u{e9}".as_bytes());
    }

    #[test]
    fn text_formats_longer_than_a_record_are_refused() {
        let text = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
                    FMT, 130, 267, BIG, Q, TimeUS\n";
        let (_, bad) = text_to_bin(text).unwrap();
        assert_eq!(bad, 1);
    }

    /// A field-less record round-trips (`bin_to_text` writes its name alone); one with
    /// something after it, and integers that are NaN, infinite or out of range for the
    /// field, are skipped rather than written as some other value.
    #[test]
    fn text_records_without_fields_and_bad_integers() {
        let text = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
                    FMT, 131, 3, MRK, , \n\
                    FMT, 132, 6, VAL, bh, A,B\n\
                    MRK\n\
                    MRK, junk\n\
                    VAL, 1, 2\n\
                    VAL, NaN, 2\n\
                    VAL, 1, inf\n\
                    VAL, 1, 70000\n\
                    VAL, 200, 2\n\
                    VAL, -128, -32768\n";
        let (bin, bad) = text_to_bin(text).unwrap();
        assert_eq!(bad, 5);
        let back = bin_to_text(&bin);
        assert_eq!(back.lines().filter(|l| *l == "MRK").count(), 1, "{back}");
        let vals: Vec<&str> = back.lines().filter(|l| l.starts_with("VAL")).collect();
        assert_eq!(vals, ["VAL, 1, 2", "VAL, -128, -32768"]);
        assert_eq!(text_to_bin(&back).unwrap(), (bin, 0));
    }

    #[test]
    fn text_formats_too_long_for_a_binary_fmt_are_refused() {
        let cols16 = (0..17).map(|i| format!("c{i}")).collect::<Vec<_>>().join(",");
        for line in [
            // A name over 4 bytes, a format over 16 characters, columns over 64 bytes.
            "FMT, 140, 7, LONGNAME, i, Value".to_string(),
            format!("FMT, 140, 71, BIG, {}, {cols16}", "i".repeat(17)),
            format!("FMT, 140, 11, WIDE, ii, {},{}", "A".repeat(40), "B".repeat(40)),
        ] {
            let fmt = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns";
            let (_, bad) = text_to_bin(&format!("{fmt}\n{line}\n")).unwrap();
            assert_eq!(bad, 1, "{line}");
        }
    }

    #[test]
    fn text_formats_keep_their_first_definition() {
        let text = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
                    FMT, 128, 12, FMT, Qf, TimeUS,X\n\
                    FMT, 130, 15, ATT, Qf, TimeUS,Roll\n\
                    FMT, 130, 15, ATT, Qf, TimeUS,Roll\n\
                    FMT, 130, 13, ATT, QH, TimeUS,Roll\n\
                    FMT, 131, 13, ATT, QH, TimeUS,Roll\n\
                    FMT, 130, 13, XYZ, QH, TimeUS,A\n\
                    ATT, 1000000, 2.5\n";
        let (bin, bad) = text_to_bin(text).unwrap();
        // FMT redefined, ATT redefined by id and by name, id 130 taken by another name.
        assert_eq!(bad, 4);
        let log = crate::parse_bin(&bin).unwrap();
        assert_eq!(log.messages["ATT"].num("Roll").as_deref().unwrap(), &[2.5]);
        // FMT for FMT and ATT, once each: the identical repeat isn't written twice.
        let fmts = bin.windows(3).filter(|w| w == &[HEAD1, HEAD2, FMT_ID]).count();
        assert_eq!(fmts, 2);
    }

    #[test]
    fn string_escapes_roundtrip() {
        let raw: &[u8] = b" a,b\\c\nd\x00e\xff ";
        let e = escape_str(raw, false);
        assert!(!e.contains(',') && !e.contains('\n'));
        assert_eq!(unescape_str(&e), raw);
        assert_eq!(escape_str(b"Hello, world\0\0\0", true), "Hello, world");
    }

    // ---- synthetic log builder
    struct B(Vec<u8>);
    impl B {
        fn fmt(&mut self, id: u8, name: &str, format: &str, cols: &str) {
            let len = 3 + format.chars().map(|c| type_size(c).unwrap()).sum::<usize>();
            write_fmt(&mut self.0, id, len as u8, name, format, cols);
        }
        fn rec(&mut self, id: u8, body: &[u8]) {
            self.0.extend([HEAD1, HEAD2, id]);
            self.0.extend_from_slice(body);
        }
    }
    fn z(s: &[u8], n: usize) -> Vec<u8> {
        let mut v = s.to_vec();
        v.resize(n, 0);
        v
    }
    fn cat(parts: &[&[u8]]) -> Vec<u8> {
        parts.concat()
    }

    #[test]
    fn text_roundtrip_end_to_end() {
        let mut b = B(Vec::new());
        b.fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
        b.fmt(130, "UNIT", "QbZ", "TimeUS,Id,Label");
        b.fmt(131, "MULT", "Qbd", "TimeUS,Id,Mult");
        b.fmt(132, "FMTU", "QBNN", "TimeUS,FmtType,UnitIds,MultIds");
        b.fmt(133, "TST", "QfdaZL", "TimeUS,F,D,Arr,Txt,Lat");
        b.rec(130, &cat(&[&1u64.to_le_bytes(), b"d", &z(b"deg", 64)]));
        b.rec(131, &cat(&[&1u64.to_le_bytes(), b"0", &1.0f64.to_le_bytes()]));
        b.rec(132, &cat(&[&1u64.to_le_bytes(), &[133], &z(b"s-d--d", 16), &z(b"F-0--0", 16)]));
        let arr: Vec<u8> = (0..32i16).flat_map(|k| (k * -3).to_le_bytes()).collect();
        for (f, txt) in [
            (f32::from_bits(AP_NAN32), &b"Hello, world"[..]),
            (f32::from_bits(0x7fc0_0001), b" x,\ny\\z\0junk "),
            (0.1, b""),
        ] {
            b.rec(
                133,
                &cat(&[
                    &2u64.to_le_bytes(),
                    &f.to_le_bytes(),
                    &f64::NAN.to_le_bytes(),
                    &arr,
                    &z(txt, 64),
                    &(-353632620i32).to_le_bytes(),
                ]),
            );
        }
        let text = bin_to_text(&b.0);
        let (back, bad) = text_to_bin(&text).unwrap();
        assert_eq!(bad, 0);
        assert_eq!(back, b.0, "binary → text → binary must be exact\n{text}");
        // The text parser sees units (from numeric ids), arrays and NaNs.
        let log = crate::parse_text(text.as_bytes()).unwrap();
        let t = &log.messages["TST"];
        assert_eq!(t.fields[t.field_index("Lat").unwrap()].unit.as_deref(), Some("deg"));
        assert!(t.num("F").as_deref().unwrap()[0].is_nan());
        assert_eq!(t.str("Txt").unwrap()[0], "Hello, world");
        match t.columns[t.field_index("Arr").unwrap()].resolved() {
            logcore::Column::Array { data, width } => assert_eq!((data[3], *width), (-9.0, 32)),
            _ => panic!("array column expected"),
        }
    }

    #[test]
    fn anonymize_moves_everything() {
        let mut b = B(Vec::new());
        b.fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
        b.fmt(130, "GPS", "QBLLf", "TimeUS,Status,Lat,Lng,Alt");
        b.fmt(131, "CMD", "QHddfB", "TimeUS,CNum,Lat,Lng,Alt,Frame");
        b.fmt(132, "OABR", "QLLLL", "TimeUS,DLt,DLg,OLt,OLg");
        b.fmt(133, "PARM", "QNff", "TimeUS,Name,Value,Default");
        b.fmt(134, "GRAW", "QI", "TimeUS,WkMS");
        b.fmt(135, "WRD", "QL", "TimeUS,Foo");
        let (la, lo) = (-353632620i32, 1491652370i32);
        let gps = |dla: i32, dlo: i32| {
            cat(&[
                &1u64.to_le_bytes(),
                &[3],
                &(la + dla).to_le_bytes(),
                &(lo + dlo).to_le_bytes(),
                &584.0f32.to_le_bytes(),
            ])
        };
        b.rec(130, &gps(0, 0));
        b.rec(130, &gps(10_000, 20_000));
        // a stale no-fix position far away must not become the origin
        b.rec(
            130,
            &cat(&[
                &1u64.to_le_bytes(),
                &[1],
                &400000000i32.to_le_bytes(),
                &100000000i32.to_le_bytes(),
                &0f32.to_le_bytes(),
            ]),
        );
        b.rec(130, &gps(-5_000, 3_000));
        for frame in [0u8, 3] {
            b.rec(
                131,
                &cat(&[
                    &1u64.to_le_bytes(),
                    &1u16.to_le_bytes(),
                    &(-35.3632620f64).to_le_bytes(),
                    &149.1652370f64.to_le_bytes(),
                    &50f32.to_le_bytes(),
                    &[frame],
                ]),
            );
        }
        b.rec(
            132,
            &cat(&[&1u64.to_le_bytes(), &la.to_le_bytes(), &lo.to_le_bytes(), &la.to_le_bytes(), &lo.to_le_bytes()]),
        );
        b.rec(
            133,
            &cat(&[
                &1u64.to_le_bytes(),
                &z(b"SIM_OPOS_LAT", 16),
                &(-35.36326f32).to_le_bytes(),
                &10.5f32.to_le_bytes(),
            ]),
        );
        b.rec(134, &cat(&[&1u64.to_le_bytes(), &7u32.to_le_bytes()]));
        b.rec(135, &cat(&[&1u64.to_le_bytes(), &la.to_le_bytes()]));

        let (out, rep) = anonymize(&b.0, (10.0, 20.0), 100.0).unwrap();
        assert_eq!(rep.records_dropped, 1);
        assert_eq!(rep.params_changed, vec!["SIM_OPOS_LAT".to_string()]);
        assert_eq!(rep.zeroed_fields, vec!["WRD.Foo".to_string()]);
        // No trace of the original coordinates in any encoding.
        for needle in [
            la.to_le_bytes().to_vec(),
            lo.to_le_bytes().to_vec(),
            (-35.3632620f64).to_le_bytes().to_vec(),
            (-35.36326f32).to_le_bytes().to_vec(),
        ] {
            assert!(!out.windows(needle.len()).any(|w| w == needle.as_slice()), "original coordinate survived");
        }
        let log = crate::parse_bin(&out).unwrap();
        // A default is a public constant: moved, it would give the shift away.
        assert_eq!(log.messages["PARM"].num("Default").as_deref().unwrap(), &[10.5]);
        let gps = &log.messages["GPS"];
        let (lat, lng, alt) = (gps.num("Lat").unwrap(), gps.num("Lng").unwrap(), gps.num("Alt").unwrap());
        // median of fixes maps to the new origin; offsets between fixes preserved
        assert!((lat[0] - 10.0).abs() < 1e-6 && (lng[0] - 20.0).abs() < 2e-3, "{} {}", lat[0], lng[0]);
        assert!(((lat[1] - lat[0]) - 0.001).abs() < 1e-6);
        let k = (-35.36326f64).to_radians().cos() / 10f64.to_radians().cos();
        assert!(((lng[1] - lng[0]) - 0.002 * k).abs() < 1e-6);
        assert_eq!(alt[0], 684.0);
        // OABR latitudes (DLt/OLt) treated as latitudes, not longitudes
        let oabr = &log.messages["OABR"];
        assert!(
            (oabr.num("DLt").unwrap()[0] - lat[0]).abs() < 1e-6 && (oabr.num("OLg").unwrap()[0] - lng[0]).abs() < 1e-6
        );
        // CMD: doubles moved; altitude shifted only for the absolute frame
        let cmd = &log.messages["CMD"];
        assert!((cmd.num("Lat").as_deref().unwrap()[0] - lat[0]).abs() < 1e-6);
        assert_eq!(cmd.num("Alt").as_deref().unwrap(), &[150.0, 50.0]);
    }

    #[test]
    fn board_ids_in_text_are_cleared() {
        let clear = |s: &str| {
            let mut b = z(s.as_bytes(), 64);
            let found = clear_board_id(&mut b);
            (found, crate::decode_str(&b))
        };
        for (text, want) in [
            ("CubeOrange 0123ABCD 89ABCDEF 01234567", "CubeOrange 00000000 00000000 00000000"),
            // The longest board name: the text is cut at 49 characters.
            ("ABoardNameOfTwentyThree 0123ABCD 89ABCDEF 0123456", "ABoardNameOfTwentyThree 00000000 00000000 0000000"),
            ("0123456789abcdef0123456789abcdef", "00000000000000000000000000000000"),
            ("esp32buzz  24 a 1f 0 9c 7", "esp32buzz  00 0 00 0 00 0"),
        ] {
            assert_eq!(clear(text), (true, want.to_string()));
        }
        for text in [
            "ArduCopter V4.8.0-dev (37845fb8)",
            "ChibiOS: 88b84600",
            "u-blox 1 HW: 00190000 SW: EXT HPG 2.10 (b0eda3)",
            "GPS 1: probing for u-blox at 230400 baud",
            "Param space used: 1638/5376",
            "1 2 3 4 5 6",
            "",
        ] {
            assert_eq!(clear(text), (false, text.to_string()));
        }
    }

    /// The vehicle's files, unique IDs, serial numbers and addresses don't outlive
    /// anonymizing; what isn't an identifier does.
    #[test]
    fn anonymize_clears_identifiers() {
        let mut b = B(Vec::new());
        b.fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
        b.fmt(130, "GPS", "QBLL", "TimeUS,Status,Lat,Lng");
        b.fmt(131, "FILE", "NIBZ", "FileName,Offset,Length,Data");
        b.fmt(132, "CAND", "QBQQZ", "TimeUS,NodeId,UID1,UID2,Name");
        b.fmt(133, "SCR", "QNI", "TimeUS,Name,Runtime");
        b.fmt(134, "PARM", "QNff", "TimeUS,Name,Value,Default");
        b.fmt(135, "SBRH", "QQ", "TimeUS,msg_flag");
        let t = 1u64.to_le_bytes();
        let (la, lo) = ((-353632620i32).to_le_bytes(), 1491652370i32.to_le_bytes());
        b.rec(130, &cat(&[&t, &[3], &la, &lo]));
        let storage = z(&cat(&[&la, &lo]), 64);
        b.rec(131, &cat(&[&z(b"@SYS/storage.bin", 16), &0u32.to_le_bytes(), &[64], &storage]));
        let (uid1, uid2) = (0x0123_4567_89AB_CDEFu64.to_le_bytes(), 0xFEDC_BA98_7654_3210u64.to_le_bytes());
        b.rec(132, &cat(&[&t, &[125], &uid1, &uid2, &z(b"org.ardupilot.gps", 64)]));
        b.rec(133, &cat(&[&t, &z(b"janes_field.lua", 16), &5u32.to_le_bytes()]));
        b.rec(135, &cat(&[&t, &t]));
        for (name, value, default) in [
            ("BRD_SERIAL_NUM", 4321.0f32, 0.0f32),
            ("BATT2_SERIAL_NUM", -1.0, -1.0),
            ("ADSB_ICAO_ID", 7654321.0, 0.0),
            ("NET_MACADDR5", 171.0, 171.0),
            ("NET_P1_IP0", 203.0, 192.0),
            ("COMPASS_DEV_ID", 97539.0, 0.0),
            ("NET_P1_TYPE", 2.0, 0.0),
        ] {
            b.rec(134, &cat(&[&t, &z(name.as_bytes(), 16), &value.to_le_bytes(), &default.to_le_bytes()]));
        }
        let (out, rep) = anonymize(&b.0, (10.0, 20.0), 100.0).unwrap();
        let gone: [&[u8]; 6] = [&la, &lo, &uid1, &uid2, b"janes_field", b"storage.bin"];
        for needle in gone {
            assert!(!out.windows(needle.len()).any(|w| w == needle), "{needle:?} survived");
        }
        assert_eq!(rep.dropped_types, ["FILE", "SBRH"]);
        assert_eq!(
            rep.ids_cleared,
            ["CAND.UID1", "CAND.UID2", "SCR.Name", "BRD_SERIAL_NUM", "ADSB_ICAO_ID", "NET_MACADDR5", "NET_P1_IP0"]
        );
        let log = crate::parse_bin(&out).unwrap();
        let p = &log.messages["PARM"];
        assert_eq!(p.num("Value").as_deref().unwrap(), &[0.0, -1.0, 0.0, 0.0, 0.0, 97539.0, 2.0]);
        assert_eq!(p.num("Default").as_deref().unwrap(), &[0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(log.messages["CAND"].str("Name").unwrap()[0], "org.ardupilot.gps");
    }

    #[test]
    fn anonymize_privacy_edge_cases() {
        let mut b = B(Vec::new());
        b.fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
        b.fmt(130, "GPS", "QBLLf", "TimeUS,Status,Lat,Lng,Alt");
        b.fmt(131, "CMD", "QHddfB", "TimeUS,CNum,Lat,Lng,Alt,Frame");
        b.fmt(132, "TERR", "QLLff", "TimeUS,Lat,Lng,TerrH,CHeight");
        b.fmt(133, "CAM", "QLLff", "TimeUS,Lat,Lng,Alt,GPSAlt");
        b.fmt(134, "HOME", "Qff", "TimeUS,HomeLat,HomeLng");
        b.fmt(135, "ADSB", "QIL", "TimeUS,ICAO_address,Lat");
        b.fmt(136, "AISR", "QI", "TimeUS,MMSI");
        let gps = |status: u8, la: i32, lo: i32| {
            cat(&[&1u64.to_le_bytes(), &[status], &la.to_le_bytes(), &lo.to_le_bytes(), &584.0f32.to_le_bytes()])
        };
        // Only a 2D fix in the log: still the reference origin.
        b.rec(130, &gps(2, 512_345_678, 1_234_567));
        // Crossing the equator: latitude exactly 0 is a real position.
        b.rec(130, &gps(2, 0, 1_234_567));
        // A command without a position (frame 0, all zero): nothing to shift.
        b.rec(131, &cat(&[&1u64.to_le_bytes(), &2u16.to_le_bytes(), &[0; 8], &[0; 8], &0f32.to_le_bytes(), &[0]]));
        let p = (512_345_678i32.to_le_bytes(), 1_234_567i32.to_le_bytes());
        b.rec(132, &cat(&[&1u64.to_le_bytes(), &p.0, &p.1, &300f32.to_le_bytes(), &20f32.to_le_bytes()]));
        b.rec(133, &cat(&[&1u64.to_le_bytes(), &p.0, &p.1, &320f32.to_le_bytes(), &321f32.to_le_bytes()]));
        b.rec(134, &cat(&[&1u64.to_le_bytes(), &51.234_57_f32.to_le_bytes(), &0.123_457_f32.to_le_bytes()]));
        b.rec(135, &cat(&[&1u64.to_le_bytes(), &0xABCDEFu32.to_le_bytes(), &p.0]));
        b.rec(136, &cat(&[&1u64.to_le_bytes(), &123456789u32.to_le_bytes()]));

        let (out, rep) = anonymize(&b.0, (10.0, 20.0), 100.0).unwrap();
        assert_eq!(rep.dropped_types, ["ADSB", "AISR"]);
        let log = crate::parse_bin(&out).unwrap();
        let gps = &log.messages["GPS"];
        let lat = gps.num("Lat").unwrap();
        assert!((lat[0] - 10.0).abs() < 1e-6, "2D-fix origin: {}", lat[0]);
        assert!((lat[1] - (10.0 - 51.2345678)).abs() < 1e-6, "equator crossing moved: {}", lat[1]);
        assert!((gps.num("Lng").as_deref().unwrap()[1] - 20.0).abs() < 1e-6);
        assert_eq!(log.messages["CMD"].num("Alt").as_deref().unwrap(), &[0.0], "offset must not leak");
        assert_eq!(log.messages["TERR"].num("TerrH").as_deref().unwrap(), &[400.0]);
        assert_eq!(log.messages["TERR"].num("CHeight").as_deref().unwrap(), &[20.0], "relative: unchanged");
        assert_eq!(log.messages["CAM"].num("GPSAlt").as_deref().unwrap(), &[421.0]);
        let home = &log.messages["HOME"];
        assert!((home.num("HomeLat").as_deref().unwrap()[0] - 10.0).abs() < 1e-4);
        assert!((home.num("HomeLng").as_deref().unwrap()[0] - 20.0).abs() < 1e-4);
        // Bad origins: refused, or kept away from the poles.
        assert!(anonymize(&b.0, (f64::NAN, 20.0), 0.0).is_err());
        let (out, _) = anonymize(&b.0, (89.999, 20.0), 0.0).unwrap();
        let log = crate::parse_bin(&out).unwrap();
        let lng = log.messages["GPS"].num("Lng").unwrap();
        assert!(lng.iter().all(|v| v.is_finite() && v.abs() <= 180.0));
        assert!((log.messages["GPS"].num("Lat").as_deref().unwrap()[0] - 85.0).abs() < 1e-6);
    }

    #[test]
    fn anonymize_finds_coordinates_by_units() {
        let mut b = B(Vec::new());
        b.fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
        b.fmt(130, "UNIT", "QbZ", "TimeUS,Id,Label");
        b.fmt(131, "MULT", "Qbd", "TimeUS,Id,Mult");
        b.fmt(132, "FMTU", "QBNN", "TimeUS,FmtType,UnitIds,MultIds");
        b.fmt(133, "GPS", "QBLLf", "TimeUS,Status,Lat,Lng,Alt");
        // Names that say nothing, units that do: degrees * 1e7, degrees as floats, and an
        // integer without the 1e-7 multiplier (zeroed).
        b.fmt(134, "XPOS", "QiifI", "TimeUS,PX,PY,Q,R");
        b.fmt(135, "YPOS", "Qff", "TimeUS,A,B");
        // The replay origin: int32 degrees * 1e7 and centimeters, logged as `I`.
        b.fmt(136, "RSO2", "III", "Lat,Lon,Alt");
        // Encodings not mapped (a scaled double, an int64): zeroed, all eight bytes.
        b.fmt(137, "ZPOS", "Qdq", "TimeUS,S,T");
        let unit = |id: u8, label: &str| cat(&[&0u64.to_le_bytes(), &[id], &z(label.as_bytes(), 64)]);
        b.rec(130, &unit(b'D', "deglatitude"));
        b.rec(130, &unit(b'U', "deglongitude"));
        b.rec(130, &unit(b'-', ""));
        b.rec(131, &cat(&[&0u64.to_le_bytes(), b"G", &1e-7f64.to_le_bytes()]));
        b.rec(131, &cat(&[&0u64.to_le_bytes(), b"-", &0f64.to_le_bytes()]));
        b.rec(130, &unit(b'm', "m"));
        b.rec(131, &cat(&[&0u64.to_le_bytes(), b"B", &1e-2f64.to_le_bytes()]));
        let fmtu =
            |t: u8, u: &str, m: &str| cat(&[&0u64.to_le_bytes(), &[t], &z(u.as_bytes(), 16), &z(m.as_bytes(), 16)]);
        b.rec(132, &fmtu(134, "-DU-D", "-GG--"));
        b.rec(132, &fmtu(135, "-DU", "---"));
        b.rec(132, &fmtu(136, "DUm", "GGB"));
        b.rec(132, &fmtu(137, "-DU", "-G-"));
        let (la, lo) = (512_345_678i32, 1_234_567i32);
        b.rec(133, &cat(&[&1u64.to_le_bytes(), &[3], &la.to_le_bytes(), &lo.to_le_bytes(), &584.0f32.to_le_bytes()]));
        b.rec(
            134,
            &cat(&[
                &1u64.to_le_bytes(),
                &la.to_le_bytes(),
                &lo.to_le_bytes(),
                &7f32.to_le_bytes(),
                &99u32.to_le_bytes(),
            ]),
        );
        b.rec(135, &cat(&[&1u64.to_le_bytes(), &51.234_57_f32.to_le_bytes(), &0.123_457_f32.to_le_bytes()]));
        b.rec(136, &cat(&[&la.to_le_bytes(), &lo.to_le_bytes(), &58_400i32.to_le_bytes()]));
        b.rec(137, &cat(&[&1u64.to_le_bytes(), &512_345_678f64.to_le_bytes(), &(lo as i64).to_le_bytes()]));

        let (out, rep) = anonymize(&b.0, (10.0, 20.0), 100.0).unwrap();
        assert_eq!(rep.zeroed_fields, ["XPOS.R", "ZPOS.S", "ZPOS.T"]);
        assert_eq!(
            rep.moved_fields,
            ["GPS.Lat", "GPS.Lng", "XPOS.PX", "XPOS.PY", "YPOS.A", "YPOS.B", "RSO2.Lat", "RSO2.Lon"]
        );
        let log = crate::parse_bin(&out).unwrap();
        let x = &log.messages["XPOS"];
        // Raw integers (the multiplier is the reader's to apply).
        assert_eq!(x.num("PX").as_deref().unwrap(), &[1e8]);
        assert_eq!(x.num("PY").as_deref().unwrap(), &[2e8]);
        assert_eq!(x.num("Q").as_deref().unwrap(), &[7.0], "a plain field is left alone");
        assert_eq!(x.num("R").as_deref().unwrap(), &[0.0]);
        let y = &log.messages["YPOS"];
        assert!((y.num("A").as_deref().unwrap()[0] - 10.0).abs() < 1e-4);
        assert!((y.num("B").as_deref().unwrap()[0] - 20.0).abs() < 1e-4);
        let r = &log.messages["RSO2"];
        assert_eq!(r.num("Lat").as_deref().unwrap(), &[1e8]);
        assert_eq!(r.num("Alt").as_deref().unwrap(), &[68_400.0], "shifted by 100 m, in centimeters");
        let zp = &log.messages["ZPOS"];
        assert_eq!((zp.num("S").as_deref().unwrap(), zp.num("T").as_deref().unwrap()), (&[0.0][..], &[0.0][..]));
    }

    #[test]
    fn anonymize_mavlink_commands_and_origin_params() {
        let mut b = B(Vec::new());
        b.fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
        b.fmt(130, "GPS", "QBLLf", "TimeUS,Status,Lat,Lng,Alt");
        b.fmt(131, "MAVC", "QIBIBBHffffiifBB", "TimeUS,TS,TC,SS,SC,Fr,Cmd,P1,P2,P3,P4,X,Y,Z,Res,WL");
        b.fmt(132, "PARM", "QNff", "TimeUS,Name,Value,Default");
        let (la, lo) = (-353632620i32, 1491652370i32);
        b.rec(130, &cat(&[&1u64.to_le_bytes(), &[3], &la.to_le_bytes(), &lo.to_le_bytes(), &584f32.to_le_bytes()]));
        let mavc = |fr: u8, cmd: u16, p: [f32; 4], x: i32, y: i32, z: f32, wl: u8| {
            let ps: Vec<u8> = p.iter().flat_map(|v| v.to_le_bytes()).collect();
            cat(&[
                &1u64.to_le_bytes(),
                &1u32.to_le_bytes(),
                &[1],
                &255u32.to_le_bytes(),
                &[190, fr],
                &cmd.to_le_bytes(),
                &ps,
                &x.to_le_bytes(),
                &y.to_le_bytes(),
                &z.to_le_bytes(),
                &[0, wl],
            ])
        };
        // COMMAND_INT DO_REPOSITION, absolute frame: position and altitude.
        b.rec(131, &mavc(5, 192, [0.0; 4], la, lo, 600.0, 0));
        // COMMAND_LONG DO_SET_HOME: logged in frame 3, but its altitude is absolute.
        b.rec(131, &mavc(3, 179, [0.0; 4], la, lo, 590.0, 1));
        // COMMAND_LONG DO_SET_ROI_LOCATION: relative altitude, unchanged.
        b.rec(131, &mavc(3, 195, [0.0; 4], la, lo, 30.0, 1));
        // COMMAND_INT in a local frame: X and Y are not a position.
        b.rec(131, &mavc(1, 192, [0.0; 4], 1234, 5678, 600.0, 0));
        // COMMAND_LONG without a position (DO_SET_SERVO): its params stay.
        b.rec(131, &mavc(3, 183, [9.0, 1500.0, 0.0, 0.0], 7, 0, 0.0, 1));
        // FIXED_MAG_CAL_YAW: latitude and longitude in degrees in P3 and P4.
        b.rec(131, &mavc(3, 42006, [90.0, 0.0, -35.36326, 149.16524], 0, 0, 0.0, 1));
        for (name, v, d) in [
            ("AHRS_ORIGIN_LAT", -35.36326f32, 0.0f32),
            ("AHRS_ORIGIN_ALT", 584.0, 0.0),
            ("BCN_LONGITUDE", 149.16524, 0.0),
            ("BCN_ALT", 584.0, 0.0),
            ("ADSB_OFFSET_LAT", 3.0, 0.0),
            // Unset altitude, and a known default: both kept, or they'd be the offset itself.
            ("SIM_OPOS_ALT", 0.0, 584.0),
        ] {
            b.rec(132, &cat(&[&1u64.to_le_bytes(), &z(name.as_bytes(), 16), &v.to_le_bytes(), &d.to_le_bytes()]));
        }

        let (out, rep) = anonymize(&b.0, (10.0, 20.0), 100.0).unwrap();
        for needle in [
            la.to_le_bytes().to_vec(),
            lo.to_le_bytes().to_vec(),
            (-35.36326f32).to_le_bytes().to_vec(),
            149.16524f32.to_le_bytes().to_vec(),
        ] {
            assert!(!out.windows(needle.len()).any(|w| w == needle.as_slice()), "original coordinate survived");
        }
        let log = crate::parse_bin(&out).unwrap();
        let m = &log.messages["MAVC"];
        let (x, y, zz) = (m.num("X").unwrap(), m.num("Y").unwrap(), m.num("Z").unwrap());
        assert!((x[0] * 1e-7 - 10.0).abs() < 1e-6 && (y[0] * 1e-7 - 20.0).abs() < 1e-6, "{} {}", x[0], y[0]);
        assert_eq!(&*zz, &[700.0, 690.0, 30.0, 600.0, 0.0, 0.0]);
        assert_eq!((x[3], y[3]), (1234.0, 5678.0), "local frame: unchanged");
        assert_eq!((x[4], m.num("P2").as_deref().unwrap()[4]), (7.0, 1500.0), "no position: unchanged");
        assert!(
            (m.num("P3").as_deref().unwrap()[5] - 10.0).abs() < 1e-4
                && (m.num("P4").as_deref().unwrap()[5] - 20.0).abs() < 1e-3
        );
        assert_eq!(rep.params_changed, ["AHRS_ORIGIN_LAT", "AHRS_ORIGIN_ALT", "BCN_LONGITUDE", "BCN_ALT"]);
        let parm = &log.messages["PARM"];
        assert_eq!(parm.num("Value").as_deref().unwrap()[1], 684.0);
        assert_eq!(parm.num("Value").as_deref().unwrap()[4], 3.0, "ADSB antenna offset: not a position");
        assert_eq!(
            (parm.num("Value").as_deref().unwrap()[5], parm.num("Default").as_deref().unwrap()[5]),
            (0.0, 584.0)
        );
        assert!(parm.num("Default").as_deref().unwrap()[..5].iter().all(|&d| d == 0.0), "defaults never shifted");
    }

    #[test]
    fn anonymize_guided_targets_and_lone_altitudes() {
        let mut b = B(Vec::new());
        b.fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
        b.fmt(130, "GPS", "QBLLf", "TimeUS,Status,Lat,Lng,Alt");
        b.fmt(131, "GUIP", "QBfffbf", "TimeUS,Type,pX,pY,pZ,Terrain,vX");
        b.fmt(132, "BARO", "Qff", "TimeUS,Alt,AltAMSL");
        b.fmt(133, "XKF1", "QBe", "TimeUS,C,OH");
        b.fmt(134, "GPA", "Qef", "TimeUS,AEl,Und");
        b.fmt(135, "FOLL", "QLLib", "TimeUS,LatE,LonE,AltE,FrmE");
        b.fmt(136, "RBCH", "iii", "OLat,OLng,OAlt");
        b.fmt(137, "MSG", "QZ", "TimeUS,Message");
        b.fmt(138, "PARM", "QNff", "TimeUS,Name,Value,Default");
        let t = 1u64.to_le_bytes();
        let (la, lo) = (-353632620i32, 1491652370i32);
        b.rec(130, &cat(&[&t, &[3], &la.to_le_bytes(), &lo.to_le_bytes(), &584f32.to_le_bytes()]));
        let mut guip = |x: f32, y: f32, z: f32, terrain: u8| {
            let p: Vec<u8> = [x, y, z].iter().flat_map(|v| v.to_le_bytes()).collect();
            b.rec(131, &cat(&[&t, &[2], &p, &[terrain], &5f32.to_le_bytes()]));
        };
        // A place, its altitude in an unknown frame, then above the terrain; meters from
        // the origin; a heading (Rover, centidegrees).
        guip(la as f32, lo as f32, 60000.0, 0);
        guip(la as f32, lo as f32, 3000.0, 1);
        guip(1200.0, -3400.0, -30.0, 0);
        guip(35999.0, 0.0, 0.0, 0);
        // Before the field elevation is known AltAMSL is the relative altitude; after, not.
        for (alt, amsl) in [(2.5f32, 2.5f32), (2.5, 586.5), (0.0, 0.0)] {
            b.rec(132, &cat(&[&t, &alt.to_le_bytes(), &amsl.to_le_bytes()]));
        }
        for oh in [0i32, 58400] {
            b.rec(133, &cat(&[&t, &[0], &oh.to_le_bytes()]));
        }
        for ael in [i32::MIN, 60400] {
            b.rec(134, &cat(&[&t, &ael.to_le_bytes(), &25.411f32.to_le_bytes()]));
        }
        for (alt, frame) in [(58400i32, 0u8), (1000, 1)] {
            b.rec(135, &cat(&[&t, &la.to_le_bytes(), &lo.to_le_bytes(), &alt.to_le_bytes(), &[frame]]));
        }
        b.rec(136, &cat(&[&la.to_le_bytes(), &lo.to_le_bytes(), &58400i32.to_le_bytes()]));
        for text in [
            "Field Elevation Set: 584m",
            "Pullup airspeed 31.0m/s alt 612.3m AMSL",
            "Loiter to alt was stuck at 612",
            "Change alt to 612.0",
        ] {
            b.rec(137, &cat(&[&t, &z(text.as_bytes(), 64)]));
        }
        for (name, value) in [
            ("BARO_FIELD_ELV", 584f32),
            ("BARO1_GND_PRESS", 101746.0),
            ("BARO3_GND_PRESS", 0.0),
            ("GND_ABS_PRESS2", 99787.6),
            ("BARO_GND_TEMP", 35.0),
        ] {
            b.rec(138, &cat(&[&t, &z(name.as_bytes(), 16), &value.to_le_bytes(), &0f32.to_le_bytes()]));
        }

        let (out, rep) = anonymize(&b.0, (10.0, 20.0), 100.0).unwrap();
        for needle in [(la as f32).to_le_bytes(), (lo as f32).to_le_bytes(), la.to_le_bytes(), lo.to_le_bytes()] {
            assert!(!out.windows(4).any(|w| w == needle), "original coordinate survived");
        }
        let log = crate::parse_bin(&out).unwrap();
        let col = |m: &str, f: &str| log.messages[m].num(f).unwrap().into_owned();
        let (x, y) = (col("GUIP", "pX"), col("GUIP", "pY"));
        assert!((x[0] * 1e-7 - 10.0).abs() < 1e-5 && (y[0] * 1e-7 - 20.0).abs() < 1e-5, "{} {}", x[0], y[0]);
        assert_eq!((x[2], y[2], x[3]), (1200.0, -3400.0, 35999.0), "not a place: unchanged");
        assert_eq!(col("GUIP", "pZ"), [0.0, 3000.0, -30.0, 0.0]);
        assert_eq!(col("GUIP", "vX"), [5.0; 4]);
        assert_eq!(col("BARO", "AltAMSL"), [2.5, 686.5, 0.0]);
        assert_eq!(col("BARO", "Alt"), [2.5, 2.5, 0.0]);
        // (raw or scaled by the format, the shift is 100 m)
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let oh = col("XKF1", "OH");
        assert!(oh[0] == 0.0 && near(oh[1], 684.0), "{oh:?}");
        // Shifted like GPS.Alt, AEl would still give the geoid height: their difference.
        assert_eq!((col("GPA", "AEl"), col("GPA", "Und")), (vec![0.0; 2], vec![0.0; 2]));
        assert_eq!(col("FOLL", "AltE"), [68400.0, 1000.0], "a relative altitude: unchanged");
        assert_eq!(col("RBCH", "OAlt"), [68400.0]);
        assert_eq!(col("PARM", "Value"), [684.0, 0.0, 0.0, 0.0, 35.0]);
        let texts: Vec<&str> = log.text.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Field Elevation Set: 000m",
                "Pullup airspeed 31.0m/s alt 000.0m AMSL",
                "Loiter to alt was stuck at 000",
                "Change alt to 612.0"
            ]
        );
        assert_eq!(
            rep.zeroed_fields,
            ["GUIP.pZ", "GPA.AEl", "GPA.Und", "MSG.Message (altitude)", "BARO1_GND_PRESS", "GND_ABS_PRESS2"]
        );
        assert!(rep.moved_fields.contains(&"GUIP.pX".to_string()) && rep.moved_fields.contains(&"GUIP.pY".to_string()));
    }

    /// An altitude above the ellipsoid beside one above sea level gives the geoid height,
    /// also when both are shifted: the first is zeroed, and its position still moves.
    #[test]
    fn anonymize_zeroes_ellipsoid_altitudes_beside_positions() {
        let mut b = B(Vec::new());
        b.fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
        let types = [(130, "GSLH", "AltMSL"), (131, "GSN1", "Alt"), (132, "AERN", "Alt"), (133, "VNKF", "Alt")];
        for (id, name, alt) in types {
            b.fmt(id, name, "Qddd", &format!("TimeUS,Lat,Lng,{alt}"));
            let p: Vec<u8> = [-35.363262f64, 149.165237, 584.0].iter().flat_map(|v| v.to_le_bytes()).collect();
            b.rec(id, &cat(&[&1u64.to_le_bytes(), &p]));
        }
        let (out, rep) = anonymize(&b.0, (10.0, 20.0), 100.0).unwrap();
        let log = crate::parse_bin(&out).unwrap();
        for (_, name, alt) in types {
            let col = |f: &str| log.messages[name].num(f).unwrap()[0];
            assert!((col("Lat") - 10.0).abs() < 1e-6 && (col("Lng") - 20.0).abs() < 1e-6, "{name} not moved");
            assert_eq!(col(alt), if name == "GSLH" { 684.0 } else { 0.0 }, "{name}.{alt}");
        }
        assert_eq!(rep.zeroed_fields, ["GSN1.Alt", "AERN.Alt", "VNKF.Alt"]);
        assert_eq!(rep.altitudes_shifted, 1);
    }

    #[test]
    fn anonymize_survives_absurd_coordinates() {
        // Huge finite garbage in a double coordinate used to spin forever in the longitude wrap.
        let mut b = B(Vec::new());
        b.fmt(FMT_ID, "FMT", "BBnNZ", "Type,Length,Name,Format,Columns");
        b.fmt(130, "GPS", "QBLLf", "TimeUS,Status,Lat,Lng,Alt");
        b.fmt(131, "CMD", "QHddfB", "TimeUS,CNum,Lat,Lng,Alt,Frame");
        b.rec(
            130,
            &cat(&[
                &1u64.to_le_bytes(),
                &[3],
                &(-353632620i32).to_le_bytes(),
                &1491652370i32.to_le_bytes(),
                &584.0f32.to_le_bytes(),
            ]),
        );
        for (lat, lng) in [(1e20f64, 1e300f64), (-1e300, -1e18), (f64::MAX, f64::MIN)] {
            b.rec(
                131,
                &cat(&[
                    &1u64.to_le_bytes(),
                    &1u16.to_le_bytes(),
                    &lat.to_le_bytes(),
                    &lng.to_le_bytes(),
                    &50f32.to_le_bytes(),
                    &[0],
                ]),
            );
        }
        let (out, _) = anonymize(&b.0, (10.0, 20.0), 0.0).unwrap();
        let log = crate::parse_bin(&out).unwrap();
        let cmd = &log.messages["CMD"];
        for (la, lo) in cmd.num("Lat").unwrap().iter().zip(cmd.num("Lng").unwrap().iter()) {
            assert!(la.abs() <= 90.0 && lo.abs() <= 180.0, "{la} {lo}");
        }
    }

    #[test]
    fn fixed_decimals() {
        assert_eq!(fixed(-1234, 2), "-12.34");
        assert_eq!(fixed(5, 2), "0.05");
        assert_eq!(fixed(-353632620, 7), "-35.3632620");
    }

    #[test]
    fn field_roundtrip() {
        for (c, v) in
            [('L', "-35.3632620"), ('c', "-0.05"), ('Q', "18446744073709551615"), ('f', "0.1"), ('E', "42949672.95")]
        {
            let mut b = Vec::new();
            encode_field(&mut b, c, v).unwrap();
            let mut out = String::new();
            field_text(&mut out, c, &b, true);
            assert_eq!(out, v, "{c}");
        }
    }
}
