//! Notes embedded in a binary log, so a shared slice carries them.
//!
//! Message types of Strake's own, defined in the file with FMT records like any other,
//! named `ZSK` (Z, a prefix ArduPilot's own messages don't use; SK, Strake) and a letter
//! for what each holds:
//!
//! - `ZSKN`, one record per piece of a note's text (64 bytes at most each):
//!   `TimeUS,Start,End,Id,Part,Brk,Author,Text`. `Start`/`End` are the note's times in
//!   microseconds (equal for a moment); `TimeUS` is where the record sits, which is `Start`
//!   moved into the file's time range (a span can begin before a slice does). `Part`
//!   orders a note's pieces; `Brk` is 1 where a piece starts a new line.
//! - `ZSKK`, one record: the flight the notes belong to, as the app identifies it
//!   (`Kind` 1: `Ident` and `Boot`, the UTC boot time; `Kind` 2: `Hash` of the file).
//! - `ZSKV`, a note's saved view, only for notes that have one: `TimeUS,Id,Part,View`,
//!   the view's text (one line, in pieces as a note's) for the note `Id`. What the text
//!   says is the app's; this crate only carries it.
//!
//! Other tools show them as more message types, with the text readable. Readers look
//! fields up by name, so fields added later are ignored by older readers.
//!
//! A message type is taken for one of these only when its fields begin with theirs
//! ([`is_note_type`], [`is_key_type`]): Lua scripts log messages of any name, and one that
//! happened to share a name is neither read as notes nor removed from an export.

use crate::{decode_num, decode_str, scan, Error, Fmt, FMT_ID, FMT_LEN, HEAD1, HEAD2};

pub const NOTE_MSG: &str = "ZSKN";
pub const KEY_MSG: &str = "ZSKK";
pub const VIEW_MSG: &str = "ZSKV";
const NOTE_FORMAT: &str = "QQQQHBZZ";
const NOTE_COLUMNS: &str = "TimeUS,Start,End,Id,Part,Brk,Author,Text";
const KEY_FORMAT: &str = "QBQdQ";
const KEY_COLUMNS: &str = "TimeUS,Kind,Ident,Boot,Hash";
const VIEW_FORMAT: &str = "QQHZ";
const VIEW_COLUMNS: &str = "TimeUS,Id,Part,View";
/// Bytes of text in one `ZSKN` record (its `Z` field).
const PIECE: usize = 64;
const AUTHOR: usize = 64;

/// A note as stored in a log. Times are the log's own, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedNote {
    pub id: u64,
    pub start: f64,
    /// Equal to `start` for a moment.
    pub end: f64,
    pub author: String,
    pub text: String,
    /// The note's saved view, as the app writes it (one line); empty for none.
    pub view: String,
}

/// The flight the notes belong to (see the app's `notes::FlightKey`). Numbers stay below
/// 2^53, so they survive readers that hold every field as a double.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EmbeddedKey {
    Flight { ident: u64, boot: f64 },
    File { hash: u64 },
}

impl EmbeddedKey {
    /// From a `ZSKK` record's fields; None for a kind this version doesn't know.
    pub fn from_fields(kind: f64, ident: f64, boot: f64, hash: f64) -> Option<Self> {
        match kind as u8 {
            1 if boot.is_finite() => Some(EmbeddedKey::Flight { ident: ident as u64, boot }),
            2 => Some(EmbeddedKey::File { hash: hash as u64 }),
            _ => None,
        }
    }
}

/// One `ZSKN` record's fields.
#[derive(Clone, Debug)]
pub struct NotePiece {
    pub id: u64,
    pub start: f64,
    pub end: f64,
    pub part: u32,
    pub brk: bool,
    pub author: String,
    pub text: String,
}

/// Notes from their pieces (in any order): pieces joined by `Part`, a new line where
/// `Brk` says. Notes in time order.
pub fn assemble(mut pieces: Vec<NotePiece>) -> Vec<EmbeddedNote> {
    pieces.sort_by(|a, b| a.id.cmp(&b.id).then(a.part.cmp(&b.part)));
    let mut out: Vec<EmbeddedNote> = Vec::new();
    for p in pieces {
        match out.last_mut() {
            Some(n) if n.id == p.id => {
                if p.brk {
                    n.text.push('\n');
                }
                n.text.push_str(&p.text);
            }
            _ => out.push(EmbeddedNote {
                id: p.id,
                start: p.start,
                end: p.end,
                author: p.author,
                text: p.text,
                view: String::new(),
            }),
        }
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.id.cmp(&b.id)));
    out
}

/// One `ZSKV` record's fields.
#[derive(Clone, Debug)]
pub struct ViewPiece {
    pub id: u64,
    pub part: u32,
    pub text: String,
}

/// Each note's view from its pieces (in any order), joined by `Part`. Pieces of a note
/// that isn't there are ignored.
pub fn attach_views(notes: &mut [EmbeddedNote], mut pieces: Vec<ViewPiece>) {
    pieces.sort_by(|a, b| a.id.cmp(&b.id).then(a.part.cmp(&b.part)));
    // (the first note of an id, should two have it)
    let mut at = std::collections::HashMap::new();
    for (i, n) in notes.iter().enumerate() {
        at.entry(n.id).or_insert(i);
    }
    for p in pieces {
        if let Some(&i) = at.get(&p.id) {
            notes[i].view.push_str(&p.text);
        }
    }
}

/// A note's text in pieces of at most [`PIECE`] bytes: each line on its own, a long line
/// broken before a space where there is one. (Readers trim trailing spaces, so a piece
/// never ends with one: the space starts the next piece instead; a run of more than
/// [`PIECE`] spaces is the one thing that can't survive, and reads back shorter.) (text,
/// starts a line).
fn pieces(text: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    for line in text.trim_end().split('\n') {
        let mut rest = line.trim_end();
        let mut first = true;
        loop {
            if rest.len() <= PIECE {
                out.push((rest, first));
                break;
            }
            let mut cut = PIECE;
            while !rest.is_char_boundary(cut) {
                cut -= 1;
            }
            // Before the last space that leaves something on this piece.
            if let Some(sp) = rest[..cut].rfind(' ').filter(|&i| rest[..i].trim_end().len() == i && i > 0) {
                cut = sp;
            } else {
                // No usable space: cut mid-word, but not after a space.
                while cut > 1 && rest.as_bytes()[cut - 1] == b' ' {
                    cut -= 1;
                }
            }
            out.push((&rest[..cut], first));
            rest = &rest[cut..];
            first = false;
        }
    }
    out
}

fn us(t: f64) -> u64 {
    (t.max(0.0) * 1e6).round() as u64
}

fn put_str(out: &mut Vec<u8>, s: &str, n: usize) {
    // Cut at a character boundary, not inside one.
    let mut end = s.len().min(n);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let start = out.len();
    out.extend_from_slice(&s.as_bytes()[..end]);
    out.resize(start + n, 0);
}

fn fmt_record(id: u8, name: &str, format: &str, columns: &str) -> Vec<u8> {
    let len = 3 + format.chars().map(|c| crate::type_size(c).unwrap()).sum::<usize>();
    let mut r = vec![HEAD1, HEAD2, FMT_ID, id, len as u8];
    put_str(&mut r, name, 4);
    put_str(&mut r, format, 16);
    put_str(&mut r, columns, 64);
    debug_assert_eq!(r.len(), FMT_LEN);
    r
}

/// A note's records: its text, then its view (if it has one and `view_id` is given).
fn note_records(id: u8, view_id: Option<u8>, n: &EmbeddedNote, time: f64) -> Vec<u8> {
    let mut out = Vec::new();
    for (part, (text, brk)) in pieces(&n.text).into_iter().enumerate() {
        out.extend([HEAD1, HEAD2, id]);
        out.extend(us(time).to_le_bytes());
        out.extend(us(n.start).to_le_bytes());
        out.extend(us(n.end).to_le_bytes());
        out.extend(n.id.to_le_bytes());
        out.extend((part.min(u16::MAX as usize) as u16).to_le_bytes());
        out.push(brk as u8);
        put_str(&mut out, &n.author, AUTHOR);
        put_str(&mut out, text, PIECE);
    }
    // A view is one line: a line break in it would be lost, so it is a space.
    let view = n.view.replace(['\n', '\r'], " ");
    if let Some(vid) = view_id.filter(|_| !view.trim().is_empty()) {
        for (part, (text, _)) in pieces(&view).into_iter().enumerate() {
            out.extend([HEAD1, HEAD2, vid]);
            out.extend(us(time).to_le_bytes());
            out.extend(n.id.to_le_bytes());
            out.extend((part.min(u16::MAX as usize) as u16).to_le_bytes());
            put_str(&mut out, text, PIECE);
        }
    }
    out
}

fn key_record(id: u8, k: &EmbeddedKey, time: f64) -> Vec<u8> {
    let (kind, ident, boot, hash) = match *k {
        EmbeddedKey::Flight { ident, boot } => (1u8, ident, boot, 0),
        EmbeddedKey::File { hash } => (2u8, 0, f64::NAN, hash),
    };
    let mut r = vec![HEAD1, HEAD2, id];
    r.extend(us(time).to_le_bytes());
    r.push(kind);
    r.extend(ident.to_le_bytes());
    r.extend(boot.to_le_bytes());
    r.extend(hash.to_le_bytes());
    r
}

/// Whether a message type named `name`, with fields `columns`, holds notes: named so, and
/// its fields beginning with a note's (later versions may add more after them).
pub fn is_note_type<S: AsRef<str>>(name: &str, columns: &[S]) -> bool {
    name == NOTE_MSG && starts_with_columns(columns, NOTE_COLUMNS)
}

/// The same for the flight's key (`ZSKK`).
pub fn is_key_type<S: AsRef<str>>(name: &str, columns: &[S]) -> bool {
    name == KEY_MSG && starts_with_columns(columns, KEY_COLUMNS)
}

/// The same for a note's view (`ZSKV`).
pub fn is_view_type<S: AsRef<str>>(name: &str, columns: &[S]) -> bool {
    name == VIEW_MSG && starts_with_columns(columns, VIEW_COLUMNS)
}

/// Whether a message type is one of Strake's: notes, key or view.
pub fn is_strake_type<S: AsRef<str>>(name: &str, columns: &[S]) -> bool {
    is_note_type(name, columns) || is_key_type(name, columns) || is_view_type(name, columns)
}

fn starts_with_columns<S: AsRef<str>>(columns: &[S], want: &str) -> bool {
    let want: Vec<&str> = want.split(',').collect();
    columns.len() >= want.len() && columns.iter().zip(&want).all(|(c, w)| c.as_ref() == *w)
}

fn is_ours(f: &Fmt) -> bool {
    is_strake_type(&f.name, &f.columns)
}

/// The record's time, if its type has one.
fn time_of(f: &Fmt, body: &[u8]) -> Option<f64> {
    f.time_field.map(|(i, scale)| decode_num(f.format[i], body, f.offsets[i]) * scale)
}

/// `data` with notes embedded, in memory: see [`embed_to`].
pub fn embed(data: &[u8], key: Option<&EmbeddedKey>, notes: &[EmbeddedNote]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(data.len() + notes.len() * 256 + 256);
    embed_to(data, key, notes, &mut out)?;
    Ok(out)
}

/// Write `data` with notes embedded to `out`: any already there are removed first, then
/// `notes` (if any) and `key` are written, each note where its time falls among the
/// records. With no notes nothing of Strake's is left in the file. Every other byte is
/// kept as it was.
///
/// Two passes over the records, holding none of them: a log of any size is copied in
/// little more memory than `out`'s buffer (with `data` mapped, see [`embed_file`]).
pub fn embed_to(
    data: &[u8],
    key: Option<&EmbeddedKey>,
    notes: &[EmbeddedNote],
    out: &mut impl std::io::Write,
) -> Result<(), Error> {
    // Pass 1: the formats, and the file's time range (where records can go).
    let mut range: Option<(f64, f64)> = None;
    let (fmts, _, _) = crate::scan_with(data, |pos, id, f| {
        if id == FMT_ID || is_ours(f) {
            return;
        }
        if let Some(t) = time_of(f, &data[pos + 3..pos + f.len]).filter(|t| t.is_finite()) {
            range = Some(range.map_or((t, t), |(a, b)| (a.min(t), b.max(t))));
        }
    });
    let ours: Vec<bool> = fmts.iter().map(|f| f.as_ref().is_some_and(is_ours)).collect();
    // The ids to write ours with: unused ones, or those ours used.
    let mut free = (0..=255u8).rev().filter(|&id| id != FMT_ID && (fmts[id as usize].is_none() || ours[id as usize]));
    // One for notes, and one each for the key and views when there are any.
    let has_view = notes.iter().any(|n| !n.view.trim().is_empty());
    let mut take = |want: bool| -> Result<u8, Error> {
        if !want || notes.is_empty() {
            return Ok(0);
        }
        free.next().ok_or_else(|| Error::Format("the log uses every message type id; no room for notes".into()))
    };
    let (note_id, key_id, view_id) = (take(true)?, take(key.is_some())?, take(has_view)?);
    let view_id = has_view.then_some(view_id);
    let (lo, hi) = range.unwrap_or((0.0, 0.0));
    let mut sorted: Vec<(f64, &EmbeddedNote)> = notes.iter().map(|n| (n.start.clamp(lo, hi), n)).collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut pending = sorted.into_iter().peekable();
    let mut header_done = notes.is_empty();
    let mut copied = 0;
    let mut failed: Option<std::io::Error> = None;
    // Pass 2: copy, leaving ours out and putting the new ones in.
    crate::scan_with(data, |pos, id, f| {
        if failed.is_some() {
            return;
        }
        let body = &data[pos + 3..pos + f.len];
        // Ours, or the FMT defining one of ours: left out.
        let drop = ours[id as usize] || (id == FMT_ID && ours[body[0] as usize]);
        // Where things go is decided by the records kept, never by one being removed.
        let t = if drop || id == FMT_ID { None } else { time_of(f, body).filter(|t| t.is_finite()) };
        let mut write = || -> std::io::Result<()> {
            if drop || t.is_some() {
                out.write_all(&data[copied..pos])?;
                copied = pos;
            }
            if let Some(t) = t {
                // Before the first timed record: the formats and the key; then each note
                // before the first record after it.
                if !header_done {
                    out.write_all(&fmt_record(note_id, NOTE_MSG, NOTE_FORMAT, NOTE_COLUMNS))?;
                    if let Some(v) = view_id {
                        out.write_all(&fmt_record(v, VIEW_MSG, VIEW_FORMAT, VIEW_COLUMNS))?;
                    }
                    if let Some(k) = key {
                        out.write_all(&fmt_record(key_id, KEY_MSG, KEY_FORMAT, KEY_COLUMNS))?;
                        out.write_all(&key_record(key_id, k, t))?;
                    }
                    header_done = true;
                }
                while let Some((nt, n)) = pending.next_if(|(nt, _)| *nt <= t) {
                    out.write_all(&note_records(note_id, view_id, n, nt))?;
                }
            }
            if drop {
                copied = pos + f.len;
            }
            Ok(())
        };
        if let Err(e) = write() {
            failed = Some(e);
        }
    });
    if let Some(e) = failed {
        return Err(e.into());
    }
    out.write_all(&data[copied..])?;
    if !header_done {
        // No timed record at all: put everything at the end.
        out.write_all(&fmt_record(note_id, NOTE_MSG, NOTE_FORMAT, NOTE_COLUMNS))?;
        if let Some(v) = view_id {
            out.write_all(&fmt_record(v, VIEW_MSG, VIEW_FORMAT, VIEW_COLUMNS))?;
        }
        if let Some(k) = key {
            out.write_all(&fmt_record(key_id, KEY_MSG, KEY_FORMAT, KEY_COLUMNS))?;
            out.write_all(&key_record(key_id, k, lo))?;
        }
    }
    for (nt, n) in pending {
        out.write_all(&note_records(note_id, view_id, n, nt))?;
    }
    Ok(())
}

/// The log at `path` with notes embedded, written to `out` (see [`embed_to`]). A large log
/// is mapped, as when it is opened, so neither it nor its copy is held in memory. If the
/// file's bytes go away part way (its drive removed), the copy would hold zeros there: that
/// is an error.
pub fn embed_file(
    path: &std::path::Path,
    key: Option<&EmbeddedKey>,
    notes: &[EmbeddedNote],
    out: &mut impl std::io::Write,
) -> Result<(), Error> {
    let progress = crate::Progress::default();
    match crate::open_mapped(path, &progress, crate::MAP_MIN)? {
        // This mapping's own guard: an earlier opening of the file lost before says
        // nothing of this one.
        (Some(map), _) => {
            embed_to(map.as_ref(), key, notes, out)?;
            if map.lost() {
                return Err(Error::Format(format!("{} became unreadable while it was copied", path.display())));
            }
            Ok(())
        }
        (None, _) => embed_to(&crate::read_file(path, &progress)?, key, notes, out),
    }
}

/// Whether the log holds any of Strake's records.
pub fn has_embedded(data: &[u8]) -> bool {
    scan(data).fmts.iter().flatten().any(is_ours)
}

/// The notes and key embedded in a binary log.
pub fn read(data: &[u8]) -> (Option<EmbeddedKey>, Vec<EmbeddedNote>) {
    let sc = scan(data);
    let field = |f: &Fmt, body: &[u8], name: &str| -> Option<f64> {
        let i = f.columns.iter().position(|c| c == name)?;
        Some(decode_num(f.format[i], body, f.offsets[i]))
    };
    let text = |f: &Fmt, body: &[u8], name: &str| -> String {
        f.columns.iter().position(|c| c == name).map_or_else(String::new, |i| {
            let n = crate::type_size(f.format[i]).unwrap_or(0);
            decode_str(&body[f.offsets[i]..f.offsets[i] + n])
        })
    };
    let mut key = None;
    let mut pieces = Vec::new();
    let mut views = Vec::new();
    for (pos, id) in sc.records.iter() {
        let f = sc.fmts[id as usize].as_ref().unwrap();
        let body = &data[pos + 3..pos + f.len];
        let num = |name| field(f, body, name).unwrap_or(f64::NAN);
        if is_view_type(&f.name, &f.columns) {
            views.push(ViewPiece { id: num("Id") as u64, part: num("Part") as u32, text: text(f, body, "View") });
        } else if key.is_none() && is_key_type(&f.name, &f.columns) {
            key = EmbeddedKey::from_fields(num("Kind"), num("Ident"), num("Boot"), num("Hash"));
        } else if is_note_type(&f.name, &f.columns) {
            pieces.push(NotePiece {
                id: num("Id") as u64,
                start: num("Start") / 1e6,
                end: num("End") / 1e6,
                part: num("Part") as u32,
                brk: num("Brk") == 1.0,
                author: text(f, body, "Author"),
                text: text(f, body, "Text"),
            });
        }
    }
    let mut notes = assemble(pieces);
    attach_views(&mut notes, views);
    (key, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny log: an FMT for ATT, and ATT records at 1..=5 s.
    fn log() -> Vec<u8> {
        let mut d = fmt_record(10, "ATT", "Qf", "TimeUS,Roll");
        for k in 1..=5u64 {
            d.extend([HEAD1, HEAD2, 10]);
            d.extend((k * 1_000_000).to_le_bytes());
            d.extend((k as f32).to_le_bytes());
        }
        d
    }

    fn note(id: u64, start: f64, end: f64, text: &str) -> EmbeddedNote {
        EmbeddedNote {
            id,
            start,
            end,
            author: "Pilot in command, ground crew".into(),
            text: text.into(),
            view: String::new(),
        }
    }

    #[test]
    fn round_trips_notes_and_key() {
        let long = "word ".repeat(40).trim_end().to_string() + "\n\nsecond paragraph, ünïcödé";
        let notes = vec![note(7, 2.5, 2.5, "a moment"), note(9, 0.5, 4.0, &long)];
        let key = EmbeddedKey::Flight { ident: (1 << 52) + 3, boot: 1_700_000_000.25 };
        let out = embed(&log(), Some(&key), &notes).unwrap();
        let (k, back) = read(&out);
        assert_eq!(k, Some(key));
        assert_eq!(back, vec![note(9, 0.5, 4.0, &long), note(7, 2.5, 2.5, "a moment")]);
        // Every original record is still there, and the log still parses.
        let log = crate::parse_bin(&out).unwrap();
        assert_eq!(log.messages["ATT"].len(), 5);
        assert!(log.messages.contains_key(NOTE_MSG));
    }

    #[test]
    fn notes_sit_in_time_order_within_the_files_range() {
        let notes = vec![note(1, 3.5, 3.5, "x"), note(2, 0.1, 9.0, "early span")];
        let out = embed(&log(), None, &notes).unwrap();
        let sc = scan(&out);
        let times: Vec<(String, f64)> = sc
            .records
            .iter()
            .filter(|&(_, id)| id != FMT_ID)
            .map(|(pos, id)| {
                let f = sc.fmts[id as usize].as_ref().unwrap();
                (f.name.clone(), time_of(f, &out[pos + 3..pos + f.len]).unwrap())
            })
            .collect();
        let names: Vec<&str> = times.iter().map(|(n, _)| n.as_str()).collect();
        // The span starting before the log is placed at its start; the moment between 3 and 4 s.
        assert_eq!(names, ["ZSKN", "ATT", "ATT", "ATT", "ZSKN", "ATT", "ATT"]);
        assert!(times.windows(2).all(|w| w[0].1 <= w[1].1), "{times:?}");
        // The note's own times are kept.
        assert_eq!(read(&out).1[0].start, 0.1);
        // Embedding again: the old records go, and the new ones are placed among the log's
        // own (the FMTs and the key before its first record, not at an old note's place).
        let again = embed(&out, Some(&EmbeddedKey::File { hash: 1 }), &[note(3, 4.5, 4.5, "y")]).unwrap();
        let sc = scan(&again);
        let names: Vec<String> = sc
            .records
            .iter()
            .map(|(pos, id)| match id {
                FMT_ID => format!("FMT:{}", crate::decode_str(&again[pos + 5..pos + 9])),
                _ => sc.fmts[id as usize].as_ref().unwrap().name.clone(),
            })
            .collect();
        assert_eq!(names, ["FMT:ATT", "FMT:ZSKN", "FMT:ZSKK", "ZSKK", "ATT", "ATT", "ATT", "ATT", "ZSKN", "ATT"]);
    }

    #[test]
    fn a_scripts_message_of_the_same_name_is_not_a_note() {
        // A Lua script may log a message of any name, with its own fields.
        let mut d = log();
        d.extend(fmt_record(11, NOTE_MSG, "Qf", "TimeUS,Val"));
        d.extend([HEAD1, HEAD2, 11]);
        d.extend(2_000_000u64.to_le_bytes());
        d.extend(1.5f32.to_le_bytes());
        assert_eq!(read(&d), (None, vec![]));
        // Not removed as Strake's own.
        assert_eq!(embed(&d, None, &[]).unwrap(), d);
    }

    /// Anonymizing drops Strake's notes and their definitions, but not a script's message
    /// that shares the name.
    #[test]
    fn anonymizing_drops_notes_by_their_fields() {
        let key = EmbeddedKey::File { hash: 9 };
        let with = embed(&log(), Some(&key), &[note(1, 2.0, 2.0, "near the school")]).unwrap();
        let (out, rep) = crate::anonymize(&with, (10.0, 20.0), 5.0).unwrap();
        assert_eq!(read(&out), (None, vec![]));
        let sc = scan(&out);
        assert!(sc.fmts.iter().flatten().all(|f| f.name == "ATT" || f.name == "FMT"), "no definitions left");
        assert!(rep.dropped_types.contains(&NOTE_MSG.to_string()));
        let mut d = log();
        d.extend(fmt_record(11, NOTE_MSG, "Qf", "TimeUS,Val"));
        d.extend([HEAD1, HEAD2, 11]);
        d.extend(2_000_000u64.to_le_bytes());
        d.extend(1.5f32.to_le_bytes());
        let (out, rep) = crate::anonymize(&d, (10.0, 20.0), 5.0).unwrap();
        assert!(rep.dropped_types.is_empty());
        assert!(crate::parse_bin(&out).unwrap().messages.contains_key(NOTE_MSG));
    }

    /// A view goes in its own records only for the notes that have one; without any, the
    /// file has no view type at all (nor a key type without a key).
    #[test]
    fn views_ride_with_their_notes() {
        let mut a = note(3, 2.0, 2.0, "with a view");
        a.view = format!("{{\"plot\":\"{}\"}}", "ATT.Roll  ATT.DesRoll ".repeat(9).trim_end());
        let b = note(4, 3.0, 3.0, "without");
        let out = embed(&log(), None, &[a.clone(), b.clone()]).unwrap();
        assert_eq!(read(&out), (None, vec![a, b.clone()]));
        let names = |d: &[u8]| scan(d).fmts.iter().flatten().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert!(names(&out).contains(&VIEW_MSG.to_string()));
        let plain = embed(&log(), None, std::slice::from_ref(&b)).unwrap();
        assert!(!names(&plain).iter().any(|n| n == VIEW_MSG || n == KEY_MSG), "{:?}", names(&plain));
        // Views of a note that isn't there are dropped.
        let mut n = vec![b];
        attach_views(&mut n, vec![ViewPiece { id: 99, part: 0, text: "x".into() }]);
        assert!(n[0].view.is_empty());
    }

    #[test]
    fn without_notes_the_file_is_left_clean() {
        let orig = log();
        let with = embed(&orig, Some(&EmbeddedKey::File { hash: 5 }), &[note(1, 2.0, 2.0, "x")]).unwrap();
        assert!(has_embedded(&with));
        assert_eq!(embed(&with, None, &[]).unwrap(), orig);
        assert_eq!(embed(&orig, None, &[]).unwrap(), orig);
        // Embedding again replaces, not adds.
        let twice = embed(&with, Some(&EmbeddedKey::File { hash: 5 }), &[note(1, 2.0, 2.0, "y")]).unwrap();
        assert_eq!(read(&twice).1, vec![note(1, 2.0, 2.0, "y")]);
        assert_eq!(twice.len(), with.len());
    }

    #[test]
    fn pieces_keep_spaces_and_lines() {
        let text = format!("{} {}\nnext", "a".repeat(60), "b".repeat(10));
        let p = pieces(&text);
        assert_eq!(p, vec![(&*"a".repeat(60), true), (&*format!(" {}", "b".repeat(10)), false), ("next", true)]);
        // No space at all: cut at 64 bytes, on a character boundary.
        let accents = "é".repeat(40);
        let p = pieces(&accents);
        assert!(p.iter().all(|(s, _)| s.len() <= PIECE));
        assert_eq!(p.iter().map(|(s, _)| *s).collect::<String>(), "é".repeat(40));
    }
}
