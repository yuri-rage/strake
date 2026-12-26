//! Notes on a log: a moment or a span, with text, kept with the flight rather than the
//! file, so they follow a log through renames, slices and anonymized copies.
//!
//! - Which flight: [`FlightKey`]. From a DataFlash log, its firmware/board identity (`VER`,
//!   or the boot text) and its UTC boot time from GPS; logs match when the identity agrees
//!   and the boot times are within [`BOOT_TOLERANCE`]. Without GPS time, or for a .tlog or
//!   CSV file, a hash of the file's ends and size. A file carrying its source's key (a
//!   slice with notes embedded, or a sidecar file) uses that.
//! - Your notes: `notes.json` in the data folder, by flight. The log is never written.
//! - Notes that came with a file (embedded in a .bin, or in a `.notes.json` sidecar beside
//!   it) are shown read-only; copying one to your notes keeps its id, and your copy is shown
//!   instead.
//!
//! Note times are the log's own time (seconds since boot for DataFlash), which slices keep.

use crate::state::{AppState, LoadedLog, LogId};
use dataflash::notes::{EmbeddedKey, EmbeddedNote};
use logcore::{Log, LogFormat};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Boot times this close (seconds) are the same boot: a slice works its boot time out
/// from other GPS samples than the whole log does, a fraction of a second apart.
pub const BOOT_TOLERANCE: f64 = 2.0;

/// Which flight a log records (see the module's notes).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlightKey {
    /// `ident`: a hash of the firmware/board identity; `boot`: UTC Unix time at log time 0.
    Flight { ident: u64, boot: f64 },
    /// A hash of the file's first and last MiB and its size.
    File { hash: u64 },
}

impl FlightKey {
    pub fn matches(&self, other: &FlightKey) -> bool {
        match (self, other) {
            (FlightKey::Flight { ident: a, boot: x }, FlightKey::Flight { ident: b, boot: y }) => {
                a == b && (x - y).abs() <= BOOT_TOLERANCE
            }
            (FlightKey::File { hash: a }, FlightKey::File { hash: b }) => a == b,
            _ => false,
        }
    }

    pub fn embedded(&self) -> EmbeddedKey {
        match *self {
            FlightKey::Flight { ident, boot } => EmbeddedKey::Flight { ident, boot },
            FlightKey::File { hash } => EmbeddedKey::File { hash },
        }
    }

    fn from_embedded(k: EmbeddedKey) -> Self {
        match k {
            EmbeddedKey::Flight { ident, boot } => FlightKey::Flight { ident, boot },
            EmbeddedKey::File { hash } => FlightKey::File { hash },
        }
    }
}

/// Largest integer every reader holds exactly (fields read as doubles).
const MASK53: u64 = (1 << 53) - 1;

/// FNV-1a, 64 bits: stable across versions and platforms, unlike std's hasher.
fn fnv(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for &b in *p {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // A separator, so ("ab", "c") and ("a", "bc") differ.
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h & MASK53
}

/// Boot text lines that identify a log without `VER` (firmware, board, frame).
const IDENT_TEXT: usize = 5;

/// The firmware/board identity of a DataFlash log: its first `VER` record, or its first
/// text messages (which slices keep, and anonymizing doesn't change).
fn ident(log: &Log) -> u64 {
    if let Some(t) = log.table("VER").filter(|t| !t.is_empty()) {
        let vals: Vec<String> = t
            .fields
            .iter()
            .zip(&t.columns)
            .filter(|(f, _)| f.name != "TimeUS")
            .map(|(f, c)| format!("{}={}", f.name, c.display(0)))
            .collect();
        let mut parts: Vec<&[u8]> = vec![b"VER"];
        parts.extend(vals.iter().map(|s| s.as_bytes()));
        return fnv(&parts);
    }
    let mut parts: Vec<&[u8]> = vec![b"MSG"];
    parts.extend(log.text.iter().take(IDENT_TEXT).map(|m| m.text.as_bytes()));
    fnv(&parts)
}

const HASH_SPAN: u64 = 1 << 20;

/// A hash of the file's first and last MiB and its size: cheap on a huge log or a slow
/// card, and the same after a rename or a copy.
pub fn file_hash(path: &Path) -> std::io::Result<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let mut head = Vec::new();
    (&mut f).take(HASH_SPAN).read_to_end(&mut head)?;
    let mut tail = Vec::new();
    if size > HASH_SPAN {
        f.seek(SeekFrom::Start(size.saturating_sub(HASH_SPAN).max(HASH_SPAN)))?;
        f.take(HASH_SPAN).read_to_end(&mut tail)?;
    }
    Ok(fnv(&[b"FILE", &size.to_le_bytes(), &head, &tail]))
}

/// Whether a table is one of Strake's records, by its name and fields: not just a message
/// of the same name.
fn is_ours(t: &logcore::MsgTable) -> bool {
    let cols: Vec<&str> = t.fields.iter().map(|f| f.name.as_str()).collect();
    dataflash::notes::is_strake_type(&t.name, &cols)
}

/// The key a log carries: from its `ZSKK` record (a slice with notes embedded).
fn embedded_key(log: &Log) -> Option<FlightKey> {
    let t = log.table(dataflash::notes::KEY_MSG).filter(|t| !t.is_empty() && is_ours(t))?;
    let f = |name| t.num_at(name, 0).unwrap_or(f64::NAN);
    EmbeddedKey::from_fields(f("Kind"), f("Ident"), f("Boot"), f("Hash")).map(FlightKey::from_embedded)
}

/// The log's own key, not one it carries: by flight for a DataFlash log with GPS time,
/// else by file.
fn own_key(log: &Log) -> Option<FlightKey> {
    let dataflash = matches!(log.format, LogFormat::DataFlashBin | LogFormat::DataFlashText);
    match log.utc_offset.filter(|b| b.is_finite()) {
        Some(boot) if dataflash => Some(FlightKey::Flight { ident: ident(log), boot }),
        _ => log.path.as_deref().and_then(|p| file_hash(p).ok()).map(|hash| FlightKey::File { hash }),
    }
}

/// A note. Times in the log's own time, seconds; `t1 == t0` for a moment.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Note {
    pub id: u64,
    pub t0: f64,
    pub t1: f64,
    pub author: String,
    pub text: String,
    /// A plot and time range kept with the note, to show again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
}

/// A saved view: a plot's series and title, and the time range shown (the log's own time,
/// seconds). Embedded in a log as this, in JSON (`ZSKV` records).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct View {
    pub title: String,
    /// The plot's series as a graph spec (`ATT.DesRoll ATT.Roll BAT.Curr:2`).
    pub plot: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<(f64, f64)>,
}

/// What the Notes pane asks the app to do with a note's view (the plots are the app's).
#[derive(Clone, Debug)]
pub enum ViewRequest {
    /// Keep the active plot and the time shown with note `id` of `log`.
    Save { log: LogId, id: u64 },
    /// Show a view of `log` in the active plot.
    Show { log: LogId, view: View },
}

/// The series a note's text names, to plot from it: each expression in backticks whose
/// fields are all in the log (`` `ATT.DesRoll - ATT.Roll` ``), and each field named outside
/// them (`RCOU.C3`, `IMU[1].GyrX`). In the order written, each once. `has` says whether a
/// `MSG.Field` is one of the log's numeric fields.
pub fn series_in(text: &str, has: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    let parts = text.split('`').count();
    for (i, part) in text.split('`').enumerate() {
        // Odd parts are inside backticks (a last one left open is plain text).
        let quoted = i % 2 == 1 && parts > i + 1;
        let fields = fields_in(part);
        if quoted {
            let e = part.trim();
            // Prose in backticks that names a field isn't an expression.
            if !e.is_empty() && !fields.is_empty() && fields.iter().all(|f| has(f)) && expr::parse(e).is_ok() {
                push(e.to_string());
            }
        } else {
            for f in fields.into_iter().filter(|f| has(f)) {
                push(f);
            }
        }
    }
    out
}

/// A time a note's text names, to put the cursor at.
#[derive(Clone, Debug, PartialEq)]
pub struct TextTime {
    /// As written (a prefix and its time joined: `utc:14:32`).
    pub text: String,
    /// The clock its prefix names (`boot:`, `start:`, `utc:`, `local:`); None, the plots'.
    pub clock: Option<crate::clock::ClockMode>,
    /// The time, without the prefix.
    pub time: String,
}

/// The times a note's text names, in the order written, each once: minutes and seconds
/// as the plots' clock writes them (`12:34`, `05:00.250`, `1:02:03`, two digits after each
/// colon), or any time after a clock's prefix (`boot:754.2`, `utc: 14:32:10`). A number
/// alone (`2 s`) is more often a length of time than a time, so it isn't one; nor is a
/// field (`ATTITUDE[1:1].roll`) or an address (`10.0.0.2:5760`).
pub fn times_in(text: &str) -> Vec<TextTime> {
    use crate::clock::{parse_duration, ClockMode};
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '[' | ']' | 'µ');
    let words: Vec<&str> = text.split(|c: char| !word(c)).filter(|w| !w.is_empty()).collect();
    // Minutes and seconds with colons, each after the first two digits (and only the last
    // with a fraction).
    let colons = |t: &str| {
        let parts: Vec<&str> = t.split(':').collect();
        (2..=3).contains(&parts.len())
            && parts[0].bytes().all(|b| b.is_ascii_digit())
            && !parts[0].is_empty()
            && parts[1..].iter().enumerate().all(|(i, p)| {
                let last = i == parts.len() - 2;
                let (whole, frac) = p.split_once('.').filter(|_| last).unwrap_or((p, "0"));
                whole.len() == 2
                    && whole.bytes().all(|b| b.is_ascii_digit())
                    && !frac.is_empty()
                    && frac.bytes().all(|b| b.is_ascii_digit())
            })
    };
    // The time in `t` (less a sentence's full stop or colon after it), read with a
    // prefix (`with`) or without.
    let time = |t: &str, with: bool| -> Option<String> {
        let t = t.trim_end_matches(['.', ':']);
        let ok = if with {
            t.starts_with(|c: char| c.is_ascii_digit())
                && parse_duration(t).is_some()
                && (!t.contains(':') || colons(t))
        } else {
            t.contains(':') && colons(t) && parse_duration(t).is_some()
        };
        ok.then(|| t.to_string())
    };
    let mut out: Vec<TextTime> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        i += 1;
        let (clock, rest) = ClockMode::split_prefix(w);
        let found = match clock {
            // A prefix written apart from its time (`utc: 14:32`): the next word, only if it
            // is a time (else it is read on its own: `Boot: utc:14:32`).
            Some(_) if rest.is_empty() => match words.get(i).and_then(|next| time(next, true)) {
                Some(t) => {
                    i += 1;
                    Some((w.to_string(), t))
                }
                None => None,
            },
            Some(_) => time(rest, true).map(|t| (w[..w.len() - rest.len()].to_string(), t)),
            None => time(rest, false).map(|t| (String::new(), t)),
        };
        let Some((prefix, t)) = found else { continue };
        let found = TextTime { text: format!("{prefix}{t}"), clock, time: t };
        if !out.contains(&found) {
            out.push(found);
        }
    }
    out
}

/// The words of `text` shaped like a field: `MSG.Field`, `MSG[1].Field` or a `.tlog`'s
/// `MSG[1:1].Field`, a message name starting with a capital letter (so prose such as "e.g."
/// isn't one).
fn fields_in(text: &str) -> Vec<String> {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '[' | ']' | ':');
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    text.split(|c: char| !word(c))
        .map(|w| w.trim_end_matches(['.', ':']))
        .filter(|w| {
            let Some((msg, field)) = w.rsplit_once('.') else { return false };
            let (name, inst) = match msg.split_once('[') {
                Some((n, rest)) => match rest.strip_suffix(']') {
                    Some(i) => (n, Some(i)),
                    None => return false,
                },
                None => (msg, None),
            };
            // An instance: a number, or a .tlog's system:component.
            let inst_ok = inst.is_none_or(|i| {
                let mut parts = i.split(':');
                let num = |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
                num(parts.next()) && parts.next().is_none_or(|p| num(Some(p))) && parts.next().is_none()
            });
            name.starts_with(|c: char| c.is_ascii_uppercase()) && ident(name) && ident(field) && inst_ok
        })
        .map(str::to_string)
        .collect()
}

impl Default for Note {
    fn default() -> Self {
        Note { id: 0, t0: 0.0, t1: 0.0, author: String::new(), text: String::new(), view: None }
    }
}

impl Note {
    pub fn new(t0: f64, t1: f64, author: &str) -> Self {
        let (t0, t1) = if t1 < t0 { (t1, t0) } else { (t0, t1) };
        let (t0, t1) = (to_us(t0), to_us(t1));
        Note { id: new_id(), t0, t1, author: author.trim().to_string(), text: String::new(), view: None }
    }

    pub fn is_span(&self) -> bool {
        self.t1 > self.t0
    }

    /// Nothing in it yet: no text and no saved view (one just added). Such a note is never
    /// saved or exported.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.view.is_none()
    }

    /// Whether any of it is in `a..=b`.
    pub fn overlaps(&self, a: f64, b: f64) -> bool {
        self.t0 <= b && self.t1 >= a
    }

    /// Its first line, for lists and labels; with no text, its saved view's title (a note can be a view alone).
    pub fn title(&self) -> &str {
        let t = self.text.trim_start();
        let line = t.lines().next().unwrap_or("").trim();
        match &self.view {
            _ if !line.is_empty() => line,
            Some(v) if !v.title.trim().is_empty() => v.title.trim(),
            Some(_) => "(saved view)",
            None => "(empty note)",
        }
    }

    pub fn embedded(&self) -> EmbeddedNote {
        EmbeddedNote {
            id: self.id,
            start: self.t0,
            end: self.t1,
            author: self.author.clone(),
            text: self.text.clone(),
            view: self.view.as_ref().and_then(|v| serde_json::to_string(v).ok()).unwrap_or_default(),
        }
    }

    fn from_embedded(n: EmbeddedNote) -> Self {
        Note {
            id: n.id & MASK53,
            t0: n.start,
            t1: n.end.max(n.start),
            author: n.author,
            text: n.text,
            // A view this version can't read is left out, not shown wrong.
            view: serde_json::from_str(&n.view).ok(),
        }
    }
}

/// A time to the whole microsecond, as logs hold note times: a note written into a log
/// reads back exactly.
pub fn to_us(t: f64) -> f64 {
    (t * 1e6).round() / 1e6
}

/// A new note id: random, below 2^53 (see [`MASK53`]), never 0.
fn new_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    (h.finish() & MASK53).max(1)
}

/// The notes a log file carries: embedded `ZSKN` records.
fn embedded_notes(log: &Log) -> Vec<Note> {
    let Some(t) = log.table(dataflash::notes::NOTE_MSG).filter(|t| is_ours(t)) else {
        return Vec::new();
    };
    let num = |name| t.num(name).map(|c| c.into_owned()).unwrap_or_default();
    let (id, start, end, part, brk) = (num("Id"), num("Start"), num("End"), num("Part"), num("Brk"));
    let (author, text) = (t.str("Author").unwrap_or(&[]), t.str("Text").unwrap_or(&[]));
    let pieces = (0..t.len())
        .filter_map(|i| {
            Some(dataflash::notes::NotePiece {
                id: *id.get(i)? as u64,
                start: start.get(i)? / 1e6,
                end: end.get(i)? / 1e6,
                part: *part.get(i)? as u32,
                brk: *brk.get(i)? == 1.0,
                author: author.get(i).cloned().unwrap_or_default(),
                text: text.get(i).cloned().unwrap_or_default(),
            })
        })
        .collect();
    let mut notes = dataflash::notes::assemble(pieces);
    if let Some(v) = log.table(dataflash::notes::VIEW_MSG).filter(|t| is_ours(t)) {
        let num = |name| v.num(name).map(|c| c.into_owned()).unwrap_or_default();
        let (id, part, text) = (num("Id"), num("Part"), v.str("View").unwrap_or(&[]));
        let pieces = (0..v.len())
            .filter_map(|i| {
                Some(dataflash::notes::ViewPiece {
                    id: *id.get(i)? as u64,
                    part: *part.get(i)? as u32,
                    text: text.get(i)?.clone(),
                })
            })
            .collect();
        dataflash::notes::attach_views(&mut notes, pieces);
    }
    notes.into_iter().map(Note::from_embedded).collect()
}

/// A notes file: the sidecar beside a log, or one exported from the Notes pane.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Sidecar {
    pub key: FlightKey,
    pub notes: Vec<Note>,
}

/// Where a log's sidecar notes file goes: beside it, `flight.tlog.notes.json`.
pub fn sidecar_path(log: &Path) -> PathBuf {
    let mut name = log.file_name().unwrap_or_default().to_os_string();
    name.push(".notes.json");
    log.with_file_name(name)
}

pub fn read_sidecar(path: &Path) -> anyhow::Result<Sidecar> {
    let s = std::fs::read_to_string(path)?;
    let mut sc: Sidecar =
        serde_json::from_str(&s).map_err(|e| anyhow::anyhow!("{} is not a notes file: {e}", path.display()))?;
    // A file edited by hand may have a span's ends the other way round.
    for n in &mut sc.notes {
        if n.t1 < n.t0 {
            std::mem::swap(&mut n.t0, &mut n.t1);
        }
    }
    Ok(sc)
}

pub fn write_sidecar(path: &Path, key: &FlightKey, notes: &[Note]) -> anyhow::Result<()> {
    let s = serde_json::to_string_pretty(&Sidecar { key: *key, notes: notes.to_vec() })?;
    crate::util::write_atomic(path, s.as_bytes())?;
    Ok(())
}

/// What a log file brings: its key, and the notes it carries (embedded and sidecar).
#[derive(Clone, Debug, Default)]
pub struct FileNotes {
    pub key: Option<FlightKey>,
    pub notes: Vec<Note>,
}

/// A log's key and the notes it carries. The key: one the file carries (embedded, then
/// sidecar), else its own.
pub fn file_notes(log: &Log) -> FileNotes {
    let mut notes = embedded_notes(log);
    let sidecar = log.path.as_deref().map(sidecar_path).filter(|p| p.is_file()).and_then(|p| read_sidecar(&p).ok());
    let key = embedded_key(log).or(sidecar.as_ref().map(|s| s.key)).or_else(|| own_key(log));
    if let Some(s) = sidecar {
        for n in s.notes {
            if !notes.iter().any(|m| m.id == n.id) {
                notes.push(n);
            }
        }
    }
    notes.sort_by(|a, b| a.t0.total_cmp(&b.t0));
    FileNotes { key, notes }
}

/// One flight's notes in the store.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FlightNotes {
    pub key: FlightKey,
    /// The log's file name when last noted, to tell entries apart in the file.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub notes: Vec<Note>,
}

/// Your notes, every flight's: `notes.json` in the data folder.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Store {
    #[serde(default)]
    pub flights: Vec<FlightNotes>,
}

const STORE_FILE: &str = "notes.json";

fn store_path() -> Option<PathBuf> {
    crate::dirs::data_dir().map(|d| d.join(STORE_FILE))
}

impl Store {
    /// Read from `path` (empty if there is no file yet), or why it can't be.
    pub fn read(path: &Path) -> anyhow::Result<Store> {
        match std::fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s).map_err(|e| anyhow::anyhow!("{} could not be read: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
            Err(e) => Err(anyhow::anyhow!("{} could not be read: {e}", path.display())),
        }
    }

    pub fn load() -> anyhow::Result<Store> {
        store_path().map_or(Ok(Store::default()), |p| Store::read(&p))
    }

    pub fn flight(&self, key: &FlightKey) -> Option<&FlightNotes> {
        self.flights.iter().find(|f| f.key.matches(key))
    }

    fn flight_mut(&mut self, key: &FlightKey, name: &str) -> &mut FlightNotes {
        match self.flights.iter().position(|f| f.key.matches(key)) {
            Some(i) => &mut self.flights[i],
            None => {
                self.flights.push(FlightNotes { key: *key, name: name.to_string(), notes: Vec::new() });
                self.flights.last_mut().unwrap()
            }
        }
    }

    pub fn mine(&self, key: &FlightKey) -> &[Note] {
        self.flight(key).map_or(&[], |f| &f.notes)
    }

    /// Add `note`, or replace the one with its id.
    pub fn put(&mut self, key: &FlightKey, name: &str, note: Note) {
        let f = self.flight_mut(key, name);
        if !name.is_empty() {
            f.name = name.to_string();
        }
        match f.notes.iter_mut().find(|n| n.id == note.id) {
            Some(n) => *n = note,
            None => f.notes.push(note),
        }
        f.notes.sort_by(|a, b| a.t0.total_cmp(&b.t0));
    }

    pub fn get_mut(&mut self, key: &FlightKey, id: u64) -> Option<&mut Note> {
        let i = self.flights.iter().position(|f| f.key.matches(key))?;
        self.flights[i].notes.iter_mut().find(|n| n.id == id)
    }

    pub fn remove(&mut self, key: &FlightKey, id: u64) {
        if let Some(i) = self.flights.iter().position(|f| f.key.matches(key)) {
            self.flights[i].notes.retain(|n| n.id != id);
            if self.flights[i].notes.is_empty() {
                self.flights.remove(i);
            }
        }
    }

    /// Write the flights `changed` into the file at `path`, as it is now on disk (another
    /// copy of Strake may have written other flights since this one read it).
    /// An empty note is not written (one just added, with nothing in it yet).
    fn save_to(&self, path: &Path, changed: &[FlightKey]) -> anyhow::Result<()> {
        let mut disk = Store::read(path)?;
        for k in changed {
            disk.flights.retain(|f| !f.key.matches(k));
            if let Some(f) = self.flight(k) {
                let mut f = f.clone();
                f.notes.retain(|n| !n.is_empty());
                if !f.notes.is_empty() {
                    disk.flights.push(f);
                }
            }
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::util::write_atomic(path, serde_json::to_string_pretty(&disk)?.as_bytes())?;
        Ok(())
    }
}

/// The notes on one log, as shown: yours, then those it carries that you have no copy of.
#[derive(Clone, Debug)]
pub struct Shown {
    pub note: Note,
    /// Yours (editable), not one the file carries.
    pub mine: bool,
}

/// Merge your notes with the file's: yours win by id. Time order.
pub fn merge(mine: &[Note], file: &[Note]) -> Vec<Shown> {
    let mut out: Vec<Shown> = mine.iter().map(|n| Shown { note: n.clone(), mine: true }).collect();
    out.extend(
        file.iter().filter(|n| !mine.iter().any(|m| m.id == n.id)).map(|n| Shown { note: n.clone(), mine: false }),
    );
    out.sort_by(|a, b| a.note.t0.total_cmp(&b.note.t0).then(a.note.id.cmp(&b.note.id)));
    out
}

/// The notes to write into an export of `a..=b` (all of them when None): not one left
/// empty (a note just added, not typed into yet).
pub fn in_range(shown: &[Shown], range: Option<(f64, f64)>) -> Vec<Note> {
    shown
        .iter()
        .filter(|s| !s.note.is_empty() && range.is_none_or(|(a, b)| s.note.overlaps(a, b)))
        .map(|s| s.note.clone())
        .collect()
}

/// The notes state of the app: the store, and per log its key and carried notes.
pub struct NotesState {
    /// Your notes; an error if the file can't be read (it is then never written).
    store: Result<Store, String>,
    /// Per open log: (its load, what the file brings).
    logs: HashMap<LogId, (crate::state::LogKey, FileNotes)>,
    /// Flights changed since the last save, and when the first change was.
    changed: Vec<FlightKey>,
    changed_at: Option<std::time::Instant>,
    /// The note selected in the Notes pane (and on plots).
    pub selected: Option<u64>,
    /// Move keyboard focus to the selected note's text.
    pub focus_text: bool,
    /// File → Export: write notes into exported .bin logs, plain and anonymized.
    pub in_exports: bool,
    pub in_anonymized: bool,
    /// Your note deleted last, and its log, to undo: until another note is selected or
    /// added, or its log closes.
    pub deleted: Option<(LogId, Note)>,
}

impl Default for NotesState {
    fn default() -> Self {
        NotesState {
            store: Store::load().map_err(|e| format!("{e:#}")),
            logs: HashMap::new(),
            changed: Vec::new(),
            changed_at: None,
            selected: None,
            focus_text: false,
            in_exports: true,
            in_anonymized: false,
            deleted: None,
        }
    }
}

/// Changes are saved this long after the first one, so typing doesn't write every key.
pub const SAVE_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

impl NotesState {
    #[cfg(test)]
    pub fn with_store(store: Store) -> Self {
        NotesState { store: Ok(store), ..Self::default() }
    }

    /// Bring the per-log cache up to date with the open logs (a new or reloaded log is
    /// read), and save changes once they have settled.
    pub fn refresh(&mut self, logs: &[LoadedLog]) -> Option<String> {
        self.logs.retain(|id, _| logs.iter().any(|l| l.id == *id));
        if self.deleted.as_ref().is_some_and(|(id, _)| !self.logs.contains_key(id)) {
            self.deleted = None;
        }
        for l in logs {
            // A live log is still being written: its key is not known until it ends.
            if l.is_live() {
                self.logs.remove(&l.id);
                continue;
            }
            if self.logs.get(&l.id).is_none_or(|(k, _)| *k != l.data_key()) {
                self.logs.insert(l.id, (l.data_key(), file_notes(&l.log)));
            }
        }
        self.prune_empty();
        if self.changed_at.is_some_and(|t| t.elapsed() >= SAVE_DELAY) {
            return self.flush();
        }
        None
    }

    /// Remove your notes left empty, except the one selected (being typed into): one
    /// added by mistake goes once another is selected, on any log.
    fn prune_empty(&mut self) {
        let sel = self.selected;
        let Ok(store) = &mut self.store else { return };
        let mut touched = Vec::new();
        for f in &mut store.flights {
            let before = f.notes.len();
            f.notes.retain(|n| Some(n.id) == sel || !n.is_empty());
            if f.notes.len() != before {
                touched.push(f.key);
            }
        }
        store.flights.retain(|f| !f.notes.is_empty());
        for k in touched {
            self.touch(k);
        }
    }

    /// Changes not saved yet.
    pub fn unsaved(&self) -> bool {
        self.changed_at.is_some()
    }

    /// Save now what changed (also when the app saves its settings, and on exit).
    pub fn flush(&mut self) -> Option<String> {
        self.changed_at = None;
        let changed = std::mem::take(&mut self.changed);
        if changed.is_empty() {
            return None;
        }
        let (Ok(store), Some(path)) = (&self.store, store_path()) else { return None };
        let e = store.save_to(&path, &changed).err()?;
        // Kept, to be saved with the next change or when the app next saves its settings
        // (and on exit), not on the next refresh: that would repeat the error every frame.
        for k in changed {
            if !self.changed.iter().any(|c| c.matches(&k)) {
                self.changed.push(k);
            }
        }
        Some(format!("Notes could not be saved: {e:#}"))
    }

    pub fn store_error(&self) -> Option<&str> {
        self.store.as_ref().err().map(String::as_str)
    }

    pub fn key(&self, log: LogId) -> Option<FlightKey> {
        self.logs.get(&log).and_then(|(_, f)| f.key)
    }

    /// The notes on `log`, yours and the file's, in time order.
    pub fn shown(&self, log: LogId) -> Vec<Shown> {
        let Some((_, f)) = self.logs.get(&log) else { return Vec::new() };
        let mine = match (&self.store, &f.key) {
            (Ok(s), Some(k)) => s.mine(k),
            _ => &[],
        };
        merge(mine, &f.notes)
    }

    fn touch(&mut self, key: FlightKey) {
        if !self.changed.iter().any(|k| k.matches(&key)) {
            self.changed.push(key);
        }
        self.changed_at.get_or_insert_with(std::time::Instant::now);
    }

    /// Add or replace one of your notes on `log`. False if notes can't be kept for it.
    pub fn put(&mut self, log: &LoadedLog, note: Note) -> bool {
        let (Some(key), Ok(store)) = (self.key(log.id), &mut self.store) else { return false };
        // A note added (or imported, perhaps the one deleted) ends Undo: it would put the
        // deleted note back over it.
        self.deleted = None;
        store.put(&key, &log.name, note);
        self.touch(key);
        true
    }

    /// One of your notes on `log`, to edit (call [`edited`](Self::edited) after a change).
    pub fn get_mut(&mut self, log: LogId, id: u64) -> Option<&mut Note> {
        let key = self.key(log)?;
        self.store.as_mut().ok()?.get_mut(&key, id)
    }

    pub fn edited(&mut self, log: LogId) {
        if let Some(k) = self.key(log) {
            self.touch(k);
        }
    }

    pub fn remove(&mut self, log: LogId, id: u64) {
        let (Some(key), Ok(store)) = (self.key(log), &mut self.store) else { return };
        if let Some(n) = store.get_mut(&key, id) {
            self.deleted = Some((log, n.clone()));
        }
        store.remove(&key, id);
        self.touch(key);
        if self.selected == Some(id) {
            self.selected = None;
        }
    }

    /// Select another note (or none). Your note left empty is removed then (on whichever
    /// log it is: see `prune_empty`).
    pub fn select(&mut self, id: Option<u64>) {
        self.selected = id;
        self.deleted = None;
        self.prune_empty();
    }

    /// Put back the note deleted last, selected. False if there is none (or its log is
    /// closed).
    pub fn undo_delete(&mut self, logs: &[LoadedLog]) -> bool {
        let Some((log, note)) = self.deleted.take() else { return false };
        let Some(l) = logs.iter().find(|l| l.id == log) else { return false };
        let id = note.id;
        self.put(l, note) && {
            self.select(Some(id));
            true
        }
    }
}

/// Why a note can't be added now, if it can't: no log, one whose notes can't be kept, your
/// notes file unreadable, or no cursor or ruler to put it at.
pub fn cant_add(st: &AppState) -> Option<String> {
    let Some(l) = st.current_log() else { return Some("Open a log first".into()) };
    if st.notes.key(l.id).is_none() {
        return Some(if l.is_live() {
            "Notes can be added once the live connection ends".into()
        } else {
            "Notes can't be kept for this log".into()
        });
    }
    if let Some(e) = st.notes.store_error() {
        return Some(format!("Notes are off: {e}"));
    }
    let placed = st.shared.cursor_t.is_some() || matches!(st.shared.ruler, Some((_, Some(_))));
    (!placed).then(|| "Click a plot to put the cursor where the note goes".into())
}

/// Add a note on the current log: across the ruler's A–B if both are set, else at the
/// cursor. Selects it and shows the Notes pane with its text focused.
pub fn add_here(st: &mut AppState) {
    let Some(l) = st.current_log() else { return };
    let span = match st.shared.ruler {
        Some((a, Some(b))) => Some((a, b)),
        _ => st.shared.cursor_t.map(|t| (t, t)),
    };
    let Some((a, b)) = span else {
        st.notices
            .push(("Click a plot to put the cursor where the note goes (Shift+click twice for a span)".into(), false));
        return;
    };
    let id = l.id;
    let (a, b) = (st.to_log_time(a), st.to_log_time(b));
    if st.notes.key(id).is_none() {
        let why = if l.is_live() { "a live connection, until it ends" } else { "this log" };
        st.notices.push((format!("Notes can't be kept for {why}"), true));
        return;
    }
    let note = Note::new(a, b, &st.settings.note_author);
    let nid = note.id;
    let l = &st.logs[st.current];
    if st.notes.put(l, note) {
        st.notes.select(Some(nid));
        st.notes.focus_text = true;
        st.show_pane = Some("Notes");
    } else if let Some(e) = st.notes.store_error() {
        st.notices.push((format!("Notes are off: {e}"), true));
    }
}

/// The notes for an export of `log` (a path): its key and the notes in `range`, yours and
/// the file's. For the command line, which has no app state: reads the log's identity and
/// your notes file.
pub fn for_file(path: &Path, range: Option<(f64, f64)>) -> anyhow::Result<(Option<FlightKey>, Vec<Note>)> {
    let is_dataflash = !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tlog"));
    let log = if is_dataflash {
        use dataflash::notes::{KEY_MSG, NOTE_MSG, VIEW_MSG};
        let keep = |n: &str| matches!(n, "VER" | "MSG" | "GPS") || [NOTE_MSG, KEY_MSG, VIEW_MSG].contains(&n);
        dataflash::parse_file_filtered(path, keep)?
    } else {
        // A .tlog has no identity of its own here: its file, or its sidecar's key.
        let mut l = Log::new(LogFormat::Tlog);
        l.path = Some(path.to_path_buf());
        l
    };
    let f = file_notes(&log);
    let mine = match (&f.key, Store::load()) {
        (Some(k), Ok(s)) => s.mine(k).to_vec(),
        (_, Err(e)) => return Err(e),
        _ => Vec::new(),
    };
    Ok((f.key, in_range(&merge(&mine, &f.notes), range)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: u64, t0: f64, text: &str) -> Note {
        Note { id, t0, t1: t0, author: String::new(), text: text.into(), view: None }
    }

    /// A note not typed into yet isn't exported.
    #[test]
    fn empty_notes_stay_out_of_exports() {
        let viewed =
            Note { view: Some(View { title: "Roll".into(), plot: "ATT.Roll".into(), x: None }), ..note(3, 3.0, "") };
        let shown: Vec<Shown> = [note(1, 1.0, "kept"), note(2, 2.0, "  \n"), viewed]
            .into_iter()
            .map(|note| Shown { note, mine: true })
            .collect();
        assert_eq!(in_range(&shown, None).iter().map(|n| n.id).collect::<Vec<_>>(), [1, 3], "a saved view is in it");
    }

    #[test]
    fn the_series_a_note_names() {
        let fields = ["ATT.Roll", "ATT.DesRoll", "IMU[1].GyrX", "RCOU.C3", "ATTITUDE[1:1].roll"];
        let has = |f: &str| fields.contains(&f);
        let text = "Roll (ATT.Roll) lags: `ATT.DesRoll - ATT.Roll`. See IMU[1].GyrX and RCOU.C3.\n\
                    Not fields: e.g. ver.2, GPS.Lat (not logged), `GPS.Alt * 2`, ATT.Roll again, \
                    `check ATT.Roll here`, IMU[x].GyrX, Note:ATT.Roll, `unclosed RCOU.C3";
        assert_eq!(series_in(text, has), ["ATT.Roll", "ATT.DesRoll - ATT.Roll", "IMU[1].GyrX", "RCOU.C3"]);
        // A .tlog's field of one system and component, also before a colon.
        assert_eq!(series_in("see ATTITUDE[1:1].roll: wobbly", has), ["ATTITUDE[1:1].roll"]);
        assert_eq!(series_in("`ATTITUDE[1:1].roll * 2`", has), ["ATTITUDE[1:1].roll * 2"]);
        assert!(series_in("nothing here", has).is_empty());
        // An expression with no fields isn't a series.
        assert!(series_in("`1 + 2`", has).is_empty());
    }

    /// Times as the clock writes them, or after a clock's prefix; not lengths of time,
    /// fields, addresses, versions or ratios.
    #[test]
    fn times_in_a_note() {
        use super::times_in;
        use crate::clock::ClockMode;
        let texts = |s: &str| times_in(s).into_iter().map(|t| t.text).collect::<Vec<_>>();
        assert_eq!(
            texts("Wobble at 05:00.250, again 12:34 and 1:02:03. Climb 12:30–12:45; see (12:34)."),
            ["05:00.250", "12:34", "1:02:03", "12:30", "12:45"]
        );
        assert_eq!(texts("boot:754.2 then UTC: 14:32:10, start:90s"), ["boot:754.2", "UTC:14:32:10", "start:90s"]);
        let t = &times_in("utc: 14:32")[0];
        assert_eq!((t.clock, t.time.as_str()), (Some(ClockMode::Utc), "14:32"));
        assert_eq!(times_in("at 12:34")[0].clock, None);
        // A lone prefix takes the next word only if it is a time.
        assert_eq!(texts("Boot: utc:14:32"), ["utc:14:32"]);
        let t = &times_in("At start: utc: 14:32")[0];
        assert_eq!((t.text.as_str(), t.clock), ("utc:14:32", Some(ClockMode::Utc)));
        assert_eq!(texts("boot: see 12:34"), ["12:34"]);
        assert!(
            texts("for 2 s, 500ms, ratio 1:2, 4:5.5, ATTITUDE[1:1].roll, 10.0.0.2:5760, V4.5.3, 1:60, utc:, boot:x")
                .is_empty(),
            "{:?}",
            texts("for 2 s, 500ms, ratio 1:2, 4:5.5, ATTITUDE[1:1].roll, 10.0.0.2:5760, V4.5.3, 1:60, utc:, boot:x")
        );
    }

    #[test]
    fn keys_match_within_the_boot_tolerance() {
        let a = FlightKey::Flight { ident: 5, boot: 1000.0 };
        assert!(a.matches(&FlightKey::Flight { ident: 5, boot: 1001.9 }));
        assert!(!a.matches(&FlightKey::Flight { ident: 5, boot: 1002.1 }));
        assert!(!a.matches(&FlightKey::Flight { ident: 6, boot: 1000.0 }));
        assert!(!a.matches(&FlightKey::File { hash: 5 }));
    }

    #[test]
    fn your_copy_replaces_the_files_note() {
        let mine = [note(2, 5.0, "my edit")];
        let file = [note(1, 1.0, "theirs"), note(2, 5.0, "original")];
        let m = merge(&mine, &file);
        let got: Vec<(&str, bool)> = m.iter().map(|s| (s.note.text.as_str(), s.mine)).collect();
        assert_eq!(got, [("theirs", false), ("my edit", true)]);
    }

    #[test]
    fn saving_keeps_other_flights_written_meanwhile() {
        let dir = crate::dirs::data_dir().unwrap().join("notes-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.json");
        let (a, b) = (FlightKey::File { hash: 1 }, FlightKey::File { hash: 2 });
        // Another copy wrote flight b.
        let mut other = Store::default();
        other.put(&b, "b.bin", note(9, 1.0, "b's"));
        other.save_to(&path, &[b]).unwrap();
        let mut mine = Store::default();
        mine.put(&a, "a.bin", note(1, 1.0, "a's"));
        mine.save_to(&path, &[a]).unwrap();
        let disk = Store::read(&path).unwrap();
        assert_eq!(disk.mine(&a)[0].text, "a's");
        assert_eq!(disk.mine(&b)[0].text, "b's");
        // Removing the last note removes the flight.
        mine.remove(&a, 1);
        mine.save_to(&path, &[a]).unwrap();
        assert_eq!(Store::read(&path).unwrap().flights.len(), 1);
        // An unreadable file is reported, not replaced.
        std::fs::write(&path, "not json").unwrap();
        assert!(mine.save_to(&path, &[a]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
    }

    /// On a SITL log: a slice with notes, an anonymized copy and a text round trip are all
    /// the same flight, and the notes come back as written.
    #[test]
    fn notes_follow_the_flight_through_exports() {
        use crate::export::{self, ExportNotes};
        let path = crate::test_logs::dir().join("logs/copter.bin");
        let log = crate::test_logs::load(&path);
        let f = file_notes(&log);
        let key = f.key.expect("a key");
        assert!(matches!(key, FlightKey::Flight { .. }), "{key:?}");
        assert!(f.notes.is_empty());
        let at = |x: f64| to_us(log.t_min + x * log.duration());
        let (t0, t1) = (at(0.4), at(0.6));
        let notes = vec![
            Note {
                id: 7,
                t0: at(0.3),
                t1: at(0.45),
                author: "me".into(),
                text: "starts before the slice".into(),
                // A view longer than one record, with spaces where pieces are cut.
                view: Some(View {
                    title: "Attitude  and \"rates\" ü".into(),
                    plot: "ATT.DesRoll ATT.Roll `RATE.RDes - RATE.R`:2 ".repeat(4).trim_end().into(),
                    x: Some((at(0.31), at(0.44))),
                }),
            },
            Note {
                id: 9,
                t0: at(0.5),
                t1: at(0.5),
                author: String::new(),
                text: "line one\n\n  line three".into(),
                view: None,
            },
        ];
        let dir = crate::dirs::data_dir().unwrap().join("notes-exports");
        std::fs::create_dir_all(&dir).unwrap();
        let file = |n: &str| dir.join(n);
        let with = ExportNotes { key: Some(key), notes: notes.clone() };
        export::slice_file(&path, &file("slice.bin"), t0, t1, false, &with).unwrap();
        let slice = crate::test_logs::load(&file("slice.bin"));
        let fs = file_notes(&slice);
        assert!(fs.key.unwrap().matches(&key));
        assert!(own_key(&slice).unwrap().matches(&key), "a slice is the same flight by its own key too");
        assert_eq!(fs.notes, notes);
        // Through the text format and back.
        export::bin_to_text_file(&file("slice.bin"), &file("slice.log")).unwrap();
        export::text_to_bin_file(&file("slice.log"), &file("back.bin")).unwrap();
        assert_eq!(file_notes(&crate::test_logs::load(&file("back.bin"))).notes, notes);
        // Without notes, nothing of Strake's: not even what the input carried.
        export::slice_file(&file("slice.bin"), &file("clean.bin"), t0, t1, false, &ExportNotes::default()).unwrap();
        assert!(!dataflash::notes::has_embedded(&std::fs::read(file("clean.bin")).unwrap()));
        // A whole copy with notes: the notes, and otherwise the log byte for byte.
        export::notes_copy_file(&path, &file("copy.bin"), &with).unwrap();
        assert_eq!(file_notes(&crate::test_logs::load(&file("copy.bin"))).notes, notes);
        // As the command line reads them for its exports, views included.
        assert_eq!(for_file(&file("copy.bin"), None).unwrap().1, notes);
        let strip = |p: &Path| dataflash::notes::embed(&std::fs::read(p).unwrap(), None, &[]).unwrap();
        assert_eq!(strip(&file("copy.bin")), std::fs::read(&path).unwrap());
        assert!(export::notes_copy_file(&file("copy.bin"), &file("copy.bin"), &with).is_err(), "never over itself");
        let tlog = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.tlog");
        assert!(export::notes_copy_file(&tlog, &file("copy.tlog"), &with).is_err(), "a .tlog can't hold them");
        // Anonymized: still the same flight.
        export::anonymize_file(&path, Some(&file("anon.bin")), &ExportNotes::default()).unwrap();
        let anon = crate::test_logs::load(&file("anon.bin"));
        assert!(own_key(&anon).unwrap().matches(&key));
        // Notes the input carried are left out, unless asked for: then they are all there, in
        // an anonymized slice too, and the file made on the way is gone.
        let none = ExportNotes::default();
        export::anonymize_file(&file("copy.bin"), Some(&file("anon.bin")), &none).unwrap();
        assert!(!dataflash::notes::has_embedded(&std::fs::read(file("anon.bin")).unwrap()));
        let gps = |p: &Path| crate::test_logs::load(p).messages["GPS"].num("Lat").unwrap()[0];
        let (r, s) = export::anonymize_file(&file("copy.bin"), Some(&file("anon-notes.bin")), &with).unwrap();
        assert!(r.positions_moved > 0 && s.contains("notes"), "{s}");
        let s = export::slice_file(&path, &file("anon-slice.bin"), t0, t1, true, &with).unwrap();
        assert!(s.contains("anonymized") && s.contains("notes"), "{s}");
        for f in ["anon-notes.bin", "anon-slice.bin"] {
            assert_eq!(file_notes(&crate::test_logs::load(&file(f))).notes, notes, "{f}");
            assert!((gps(&file(f)) - gps(&path)).abs() > 1e-6, "{f}: moved");
        }
        let left = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".part"));
        assert_eq!(left.count(), 0, "no temporary file left");
        // Another log is another flight.
        let plane = crate::test_logs::load(&crate::test_logs::dir().join("logs/plane.bin"));
        assert!(!file_notes(&plane).key.unwrap().matches(&key));
    }

    #[test]
    fn empty_notes_are_never_saved_and_go_when_another_is_selected() {
        let dir = crate::dirs::data_dir().unwrap().join("notes-empty");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.json");
        let k = FlightKey::File { hash: 3 };
        let mut st = NotesState::with_store(Store::default());
        let store = st.store.as_mut().unwrap();
        store.put(&k, "a.bin", note(1, 1.0, ""));
        store.put(&k, "a.bin", note(2, 2.0, "kept"));
        // No text, but a view kept with it: not empty.
        let view = Some(View { title: String::new(), plot: "ATT.Roll".into(), x: Some((1.0, 2.0)) });
        store.put(&k, "a.bin", Note { view, ..note(3, 3.0, " ") });
        st.selected = Some(1);
        st.store.as_ref().unwrap().save_to(&path, &[k]).unwrap();
        let ids = |s: &Store| s.mine(&k).iter().map(|n| n.id).collect::<Vec<_>>();
        assert_eq!(ids(&Store::read(&path).unwrap()), [2, 3], "the empty note isn't written");
        st.prune_empty();
        assert_eq!(ids(st.store.as_ref().unwrap()), [1, 2, 3], "the selected one stays while it's typed into");
        st.select(Some(2));
        assert_eq!(ids(st.store.as_ref().unwrap()), [2, 3]);
    }

    /// A deleted note comes back with Undo, selected; selecting another note forgets it.
    #[test]
    fn a_deleted_note_comes_back() {
        let k = FlightKey::File { hash: 4 };
        let mut st = NotesState::with_store(Store::default());
        let l = LoadedLog::new(Log::new(LogFormat::Tlog), 5);
        st.logs.insert(5, (l.data_key(), FileNotes { key: Some(k), notes: Vec::new() }));
        let logs = [l];
        assert!(st.put(&logs[0], note(1, 1.0, "gusty")));
        assert!(st.put(&logs[0], note(2, 2.0, "landed")));
        let ids = |st: &NotesState| st.shown(5).iter().map(|s| s.note.id).collect::<Vec<_>>();
        st.remove(5, 1);
        assert_eq!(ids(&st), [2]);
        assert!(st.undo_delete(&logs));
        assert_eq!((ids(&st), st.selected), (vec![1, 2], Some(1)));
        assert!(!st.undo_delete(&logs), "once");
        st.remove(5, 2);
        st.select(Some(1));
        assert!(!st.undo_delete(&logs), "forgotten once another note is selected");
        assert_eq!(ids(&st), [1]);
        // A note put (added, imported) ends it too, even the deleted one put back.
        st.remove(5, 1);
        assert!(st.put(&logs[0], note(1, 1.0, "imported")));
        assert!(!st.undo_delete(&logs), "forgotten once a note is put");
        assert_eq!(st.shown(5)[0].note.text, "imported");
    }

    #[test]
    fn titles_and_overlaps() {
        let mut n = note(1, 10.0, "\n  first line  \nsecond");
        assert_eq!(n.title(), "first line");
        n.t1 = 20.0;
        assert!(n.overlaps(15.0, 30.0) && n.overlaps(0.0, 10.0) && !n.overlaps(20.5, 30.0));
        assert_eq!(note(2, 0.0, " ").title(), "(empty note)");
        let mut v = note(3, 0.0, "");
        v.view = Some(View { title: "Roll tracking".into(), ..Default::default() });
        assert_eq!(v.title(), "Roll tracking", "a view alone is titled by it");
        v.view = Some(View::default());
        assert_eq!(v.title(), "(saved view)");
    }
}
