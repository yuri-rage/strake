//! Read a CSV file of numbers (from a thrust stand, an oscilloscope, a script) as a log of
//! one message, `CSV`, so it can be plotted beside a flight log and lined up with it.
//!
//! - The delimiter is found from the header: comma, semicolon, tab, `|`, or runs of spaces.
//!   With semicolons, a decimal comma (`1,5`) reads as a decimal point. Quoted cells may
//!   hold the delimiter and line breaks. [`CsvOptions`] can set the delimiter, and skip
//!   lines at the top (a title, a tool's preamble).
//! - The first line is a header unless every cell in it is a number. A unit in the header,
//!   `Thrust (g)` or `Thrust [g]`, becomes the field's unit; names become identifiers
//!   (`Thrust`), so expressions read `CSV.Thrust`.
//! - Columns of text with few different values (`OK`, `LOW`, a mode name) become discrete
//!   fields: numbers 0, 1, … in order of appearance, named by the text. Other text columns
//!   are left out, with a warning.
//! - Dates and times (`2026-12-22T10:20:30.5Z`, `2026-12-22 10:20:30`, `10:20:30`) read as
//!   seconds: Unix time with a date (UTC unless the cell gives an offset), seconds of the
//!   day without one (a step back past midnight goes on to the next day).
//! - Times come from the column named like a time (`time`, `Time (ms)`, `timestamp`,
//!   `TimeUS`, `date`), else the first column of dates or times, else the first column if it
//!   never goes down, else the row number. The unit is read from the name, else from the
//!   size of the values (Unix epoch seconds, ms, µs or ns), else taken as seconds. Times
//!   start at 0 at the first row, except time since boot (`TimeUS`, `TimeMS`,
//!   `time_boot_ms`), which keeps its values so a table exported from a flight log lines up
//!   with it; epoch times also give the log its wall-clock time. A
//!   [`CsvTime`] chooses instead; [`retime`] applies one to a file already read.

use logcore::{
    Column, CsvCommas, CsvDelimiter, CsvOptions, CsvTime, CsvTimeUnit, EnumTable, FieldMeta, Log, LogFormat, MsgTable,
};
use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

/// The one message a CSV file's columns go in.
pub const MESSAGE: &str = "CSV";

/// The most different texts a column can hold and still be read as discrete values.
const MAX_LEVELS: usize = 256;

/// Lines of the file kept to show how it was read.
const HEAD_LINES: usize = 12;

pub fn parse_file(path: &Path, opts: Option<&CsvOptions>) -> anyhow::Result<Log> {
    let bytes = std::fs::read(path)?;
    let mut log = parse_bytes(&bytes, opts)?;
    log.path = Some(path.to_path_buf());
    log.file_size = bytes.len() as u64;
    Ok(log)
}

/// The cells of one record: borrowed from the text unless a quote had to be undone.
type Record<'a> = Vec<Cow<'a, str>>;

/// The records of `text` (blank lines and `#` comments left out), split at `d`. A quoted
/// cell (`"a, b"`, `""` for a quote) may hold the delimiter and line breaks.
fn records(text: &str, d: CsvDelimiter) -> impl Iterator<Item = Record<'_>> {
    let mut rest = text;
    std::iter::from_fn(move || loop {
        if rest.is_empty() {
            return None;
        }
        // Spaces: runs of spaces or tabs, quotes still holding a cell together.
        let (c, spaces) = d.char().map_or((b' ', true), |c| (c as u8, false));
        let is_delim = |x: u8| x == c || (spaces && x == b'\t');
        // A blank or comment line, outside any record.
        let line_end = rest.find('\n').map_or(rest.len(), |i| i + 1);
        let trimmed = rest[..line_end].trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            rest = &rest[line_end..];
            continue;
        }
        let src: &str = rest;
        let mut cells: Record = Vec::new();
        let mut start = 0usize;
        let mut owned: Option<String> = None;
        let mut quoted = false;
        let bytes = src.as_bytes();
        let mut i = 0usize;
        let cell = |from: usize, to: usize, owned: &mut Option<String>| -> Cow<'_, str> {
            match owned.take() {
                Some(s) => Cow::Owned(s.trim().to_string()),
                None => Cow::Borrowed(src[from..to].trim()),
            }
        };
        loop {
            if i >= bytes.len() {
                cells.push(cell(start, i, &mut owned));
                rest = "";
                break;
            }
            let b = bytes[i];
            if b == b'"' {
                // Quotes make an owned cell: the text without them.
                let o = owned.get_or_insert_with(|| src[start..i].to_string());
                if quoted && bytes.get(i + 1) == Some(&b'"') {
                    o.push('"');
                    i += 2;
                    continue;
                }
                quoted = !quoted;
                i += 1;
                continue;
            }
            if !quoted && is_delim(b) {
                cells.push(cell(start, i, &mut owned));
                i += 1;
                start = i;
                continue;
            }
            if !quoted && b == b'\n' {
                cells.push(cell(start, i, &mut owned));
                rest = &src[i + 1..];
                break;
            }
            // Up to the next byte that matters, at once (each is ASCII, so a char boundary;
            // a CRLF's `\r` goes with the cell's trim).
            let j = bytes[i + 1..]
                .iter()
                .position(|&x| x == b'"' || x == b'\n' || is_delim(x))
                .map_or(bytes.len(), |k| i + 1 + k);
            if let Some(o) = owned.as_mut() {
                o.push_str(&src[i..j]);
            }
            i = j;
        }
        if spaces {
            // Runs of spaces are one delimiter: no empty cells between them.
            cells.retain(|c| !matches!(c, Cow::Borrowed("")));
        }
        return Some(cells);
    })
}

/// The first lines of `from` with text (not blank, not `#` comments), each a whole record:
/// a line break inside quotes doesn't end one. A quote opens only at a cell's start, so a
/// stray one in a title line (`5" display`) doesn't swallow the rest.
fn sample(from: &str) -> Vec<&str> {
    fn push<'a>(out: &mut Vec<&'a str>, l: &'a str) -> bool {
        let l = l.trim();
        if !l.is_empty() && !l.starts_with('#') {
            out.push(l);
        }
        out.len() < 20
    }
    let mut out = Vec::new();
    let (mut start, mut quoted, mut prev) = (0usize, false, b'\n');
    for (i, b) in from.bytes().enumerate() {
        match b {
            b'"' if quoted => quoted = false,
            b'"' if matches!(prev, b'\n' | b',' | b';' | b'\t' | b'|' | b' ') => quoted = true,
            b'\n' if !quoted => {
                if !push(&mut out, &from[start..i]) {
                    return out;
                }
                start = i + 1;
            }
            _ => {}
        }
        prev = b;
    }
    push(&mut out, &from[start..]);
    out
}

/// How many of each candidate delimiter `line` has, outside quotes.
fn delimiter_counts(line: &str) -> [usize; 4] {
    let mut quoted = false;
    let mut counts = [0usize; 4];
    for b in line.bytes() {
        if b == b'"' {
            quoted = !quoted;
        } else if !quoted {
            if let Some(i) = CANDIDATES.iter().position(|&(c, _)| c == b) {
                counts[i] += 1;
            }
        }
    }
    counts
}

const CANDIDATES: [(u8, CsvDelimiter); 4] = [
    (b',', CsvDelimiter::Comma),
    (b';', CsvDelimiter::Semicolon),
    (b'\t', CsvDelimiter::Tab),
    (b'|', CsvDelimiter::Pipe),
];

/// The most common value of `v` (the later one on a tie: a table's rows come after any
/// preamble).
fn mode(v: &[usize]) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None;
    for &x in v.iter().rev() {
        let n = v.iter().filter(|&&y| y == x).count();
        if best.is_none_or(|(_, bn)| n > bn) {
            best = Some((x, n));
        }
    }
    best.map(|(x, _)| x)
}

/// The delimiter of `lines` (the first lines with text): the candidate that the most lines
/// at the end (the table's rows) have the same number of, above 0; then the one most lines
/// have their usual number of. Spaces when none.
fn sniff(lines: &[&str]) -> CsvDelimiter {
    let counts: Vec<[usize; 4]> = lines.iter().map(|l| delimiter_counts(l)).collect();
    let score = |i: usize| {
        let col: Vec<usize> = counts.iter().map(|c| c[i]).collect();
        let last = col.last().copied().unwrap_or(0);
        let run = if last == 0 { 0 } else { col.iter().rev().take_while(|&&x| x == last).count() };
        match mode(&col) {
            Some(m) if m > 0 => (run, col.iter().filter(|&&x| x == m).count(), m),
            _ => (run, 0, 0),
        }
    };
    match (0..4).max_by_key(|&i| (score(i), std::cmp::Reverse(i))) {
        Some(i) if score(i).0 > 0 || score(i).1 > 0 => CANDIDATES[i].1,
        _ => CsvDelimiter::Spaces,
    }
}

/// Lines at the top of `lines` that aren't part of the table: before the first with the
/// usual number of delimiters `d`.
fn preamble(lines: &[&str], d: CsvDelimiter) -> usize {
    let Some(i) = CANDIDATES.iter().position(|&(_, x)| x == d) else { return 0 };
    let counts: Vec<usize> = lines.iter().map(|l| delimiter_counts(l)[i]).collect();
    let Some(m) = mode(&counts) else { return 0 };
    counts.iter().position(|&c| c == m).unwrap_or(0)
}

/// Days from 1970-01-01 to a civil date (proleptic Gregorian; Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// A date or time cell as seconds, and whether it had a date: Unix time for
/// `YYYY-MM-DD[(T| )HH:MM[:SS[.f]]][Z|±HH[:MM]]` (also with `/`), seconds of the day for
/// `HH:MM[:SS[.f]]`. Not a plain number.
fn time_cell(s: &str) -> Option<(f64, bool)> {
    let s = s.trim();
    let digits =
        |t: &str, n: usize| (t.len() == n && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse::<i64>().ok())?;
    // The time of day, with a zone offset in seconds if one ends it.
    let clock = |t: &str| -> Option<(f64, f64)> {
        let (t, zone) = if let Some(t) = t.strip_suffix(['Z', 'z']) {
            (t, 0.0)
        } else if let Some(i) = t.rfind(['+', '-']).filter(|&i| i >= 5) {
            // ±HH, ±HHMM or ±HH:MM, within a day
            let z = &t[i + 1..];
            if !z.is_ascii() {
                return None; // text (`Modus: Auto-Tür`), and not to be cut inside a letter
            }
            let z = if z.len() == 5 && z.as_bytes()[2] == b':' { format!("{}{}", &z[..2], &z[3..]) } else { z.into() };
            let (h, m) = match z.len() {
                2 => (digits(&z, 2)?, 0),
                4 => (digits(&z[..2], 2)?, digits(&z[2..], 2)?),
                _ => return None,
            };
            if h > 23 || m > 59 {
                return None;
            }
            let sign = if t.as_bytes()[i] == b'-' { -1.0 } else { 1.0 };
            (&t[..i], sign * (h * 3600 + m * 60) as f64)
        } else {
            (t, 0.0)
        };
        let mut parts = t.split(':');
        let h = parts.next()?;
        let h: i64 = (1..=2).contains(&h.len()).then(|| h.parse().ok())??;
        let m = digits(parts.next()?, 2)?;
        let sec = match parts.next() {
            None => 0.0,
            Some(x) => {
                let (whole, frac) = x.split_once(['.', ',']).unwrap_or((x, ""));
                digits(whole, 2)? as f64
                    + if frac.is_empty() {
                        0.0
                    } else {
                        format!("0.{frac}").parse::<f64>().ok().filter(|_| frac.bytes().all(|b| b.is_ascii_digit()))?
                    }
            }
        };
        (parts.next().is_none() && h < 24 && m < 60 && sec < 61.0).then_some(((h * 3600 + m * 60) as f64 + sec, zone))
    };
    let date = |d: &str| -> Option<i64> {
        let mut p = d.split(['-', '/']);
        let y = digits(p.next()?, 4)?;
        let part = |t: &str| digits(t, 1).or_else(|| digits(t, 2));
        let (m, dd) = (part(p.next()?)?, part(p.next()?)?);
        let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
        let days_in = match m {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        (p.next().is_none() && (1..=days_in).contains(&dd)).then(|| days_from_civil(y, m, dd))
    };
    if s.len() >= 8 && matches!(s.as_bytes()[4], b'-' | b'/') {
        // The date runs to the T or space before the time (`2026/1/2 10:20` too).
        let (d, t) = match s.find(['T', 't', ' ']) {
            Some(i) => (&s[..i], Some(s[i + 1..].trim_start())),
            None => (s, None),
        };
        let days = date(d)?;
        let (secs, zone) = match t {
            Some(t) => clock(t)?,
            None => (0.0, 0.0),
        };
        return Some((days as f64 * 86400.0 + secs - zone, true));
    }
    if s.contains(':') {
        // a time of day with an offset: the same moment in UTC, within the day
        return clock(s).map(|(t, z)| ((t - z).rem_euclid(86400.0), false));
    }
    None
}

/// A column's text cells as discrete values while it is read: numbered in order of
/// appearance, up to [`MAX_LEVELS`] different ones (past that, `over`, and nothing kept).
#[derive(Default)]
struct Levels {
    codes: Vec<f64>,
    names: Vec<String>,
    index: std::collections::HashMap<String, u32>,
    over: bool,
}

impl Levels {
    /// The next row: its text, or none (NaN).
    fn push(&mut self, text: Option<&str>) {
        if self.over {
            return;
        }
        let Some(t) = text else {
            self.codes.push(f64::NAN);
            return;
        };
        let k = match self.index.get(t) {
            Some(&k) => k,
            None if self.names.len() < MAX_LEVELS => {
                let k = self.names.len() as u32;
                self.names.push(t.to_string());
                self.index.insert(t.to_string(), k);
                k
            }
            None => {
                // Too many to name: a skipped column, so its rows needn't be kept.
                *self = Levels { over: true, ..Default::default() };
                return;
            }
        };
        self.codes.push(k as f64);
    }
}

/// One column as read, before timing.
#[derive(Debug)]
struct Field {
    meta: FieldMeta,
    values: Vec<f64>,
    /// Whole numbers too big for an f64 to hold exactly (Unix ns), read as integers, for
    /// subtracting exactly when this column gives the times.
    exact: Option<Vec<Option<i64>>>,
    /// The values are dates and times (in seconds), not plain numbers.
    clock: bool,
    /// Names for a column of text read as discrete values.
    levels: Option<Arc<EnumTable>>,
}

/// A CSV file as read, before its rows are timed: kept with the log, to time it by another
/// column without reading the file again.
#[derive(Debug)]
pub struct Parsed {
    fields: Vec<Field>,
    rows: usize,
    warnings: Vec<String>,
    /// How it was read (the time is chosen later).
    pub skip: usize,
    pub delimiter: CsvDelimiter,
    /// What commas in numbers were read as, if the user said.
    pub commas: Option<CsvCommas>,
    /// Some cells are numbers with commas (`1,5`, `1,500`): what they mean is the user's
    /// to say.
    pub has_commas: bool,
    /// The first lines of the file, as they are, to show how it was read.
    pub head: Vec<String>,
}

pub fn parse_bytes(bytes: &[u8], opts: Option<&CsvOptions>) -> anyhow::Result<Log> {
    let default = CsvOptions::default();
    let opts = opts.unwrap_or(&default);
    let parsed = Arc::new(read(bytes, opts.skip, opts.delimiter, opts.commas)?);
    build(parsed, opts.time.as_ref())
}

/// The log of a CSV file read before, timed as `time` says, without the file. `None` if
/// `log` isn't such a log.
pub fn retime(log: &Log, time: &CsvTime) -> Option<anyhow::Result<Log>> {
    let parsed = parsed(log)?;
    Some(build(parsed, Some(time)).map(|mut l| {
        l.path = log.path.clone();
        l.file_size = log.file_size;
        l
    }))
}

/// What reading a CSV file kept, if `log` is one.
pub fn parsed(log: &Log) -> Option<Arc<Parsed>> {
    log.retained.clone()?.downcast::<Parsed>().ok()
}

impl Parsed {
    /// The unit a column's times would be read in by themselves: seconds for dates and
    /// times, else from its name or unit, else from the size of its first value.
    pub fn unit_for(&self, name: &str) -> CsvTimeUnit {
        let Some(f) = self.fields.iter().find(|f| f.meta.name == name) else { return CsvTimeUnit::Seconds };
        if f.clock {
            return CsvTimeUnit::Seconds;
        }
        time_name(&f.meta.name, f.meta.unit.as_deref()).flatten().unwrap_or_else(|| {
            unit_from_size(f.values.iter().copied().filter(|x| x.is_finite()).reduce(f64::min).unwrap_or(0.0))
        })
    }

    /// Whether the field named `name` holds dates or times (always in seconds).
    pub fn is_clock(&self, name: &str) -> bool {
        self.fields.iter().any(|f| f.clock && f.meta.name == name)
    }
}

/// The file's records, typed into columns.
fn read(
    bytes: &[u8],
    skip: Option<usize>,
    delimiter: Option<CsvDelimiter>,
    commas: Option<CsvCommas>,
) -> anyhow::Result<Parsed> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    // The first lines with text, to find the delimiter and any preamble from.

    let past = |n: usize| {
        let mut body = text;
        for _ in 0..n {
            body = body.split_once('\n').map_or("", |(_, r)| r);
        }
        body
    };
    let given = sample(past(skip.unwrap_or(0)));
    anyhow::ensure!(!given.is_empty(), "the file has no rows");
    let delim = delimiter.unwrap_or_else(|| sniff(&given));
    // Lines before the table, unless told: counted in the file's own lines, blank and
    // comment lines included.
    let skip = skip.unwrap_or_else(|| {
        let n = preamble(&given, delim);
        // (a record with a quoted line break is found by its first line)
        let first_row = given.get(n).and_then(|r| r.lines().next()).unwrap_or("").trim();
        text.lines().position(|l| l.trim() == first_row).unwrap_or(0)
    });
    // The first lines, as they are: those skipped and then some of the table.
    let head: Vec<String> = text.lines().take(HEAD_LINES + skip).map(str::to_string).collect();
    let body = past(skip);
    let mut recs = records(body, delim).peekable();
    let first = recs.next().ok_or_else(|| anyhow::anyhow!("the file has no rows"))?;
    // (a number with commas is a number for telling a header, whatever they mean)
    let is_num = |c: &str| number(c, commas).is_some() || comma_number(c);
    // A header: some column whose first cell is text over a number below it. (Text over
    // text is a text column, as likely in a headerless file.) With one row, any text.
    let has_header = match recs.peek() {
        Some(below) => first.iter().zip(below).any(|(h, b)| !is_num(h) && (is_num(b) || time_cell(b).is_some())),
        // (a date or time is a value, not a name)
        None => first.iter().any(|c| !is_num(c) && time_cell(c).is_none()),
    };
    let width = first.len();
    anyhow::ensure!(width >= 1, "the file has no columns");
    let head_cells: Vec<String> = first.iter().map(|c| c.to_string()).collect();

    // Each column's numbers (NaN where a cell isn't one), and its other cells, each only for
    // columns that have any: started (back-filled) at the first such cell.
    let mut nums: Vec<Option<Vec<f64>>> = vec![None; width];
    // Dates and times, and text, only for columns that have any: started (back-filled) at
    // the first such cell.
    let mut clocks: Vec<Option<Vec<f64>>> = vec![None; width];
    let mut clock_dated = vec![false; width];
    let mut texts: Vec<Option<Levels>> = (0..width).map(|_| None).collect();
    let mut text_cells = vec![0usize; width];
    let mut clock_cells = vec![0usize; width];
    let mut big: Vec<Option<Vec<Option<i64>>>> = vec![None; width];
    let mut comma_cells = vec![0usize; width];
    let mut ragged = 0usize;
    let rows = if has_header { None } else { Some(first) };
    let mut n = 0usize;
    for cells in rows.into_iter().chain(recs) {
        if cells.len() != width {
            ragged += 1;
        }
        for i in 0..width {
            let cell = cells.get(i).map_or("", |c| c.as_ref());
            let v = number(cell, commas);
            // A number with commas not yet explained: a gap, not text.
            let unexplained = v.is_none() && commas.is_none() && comma_number(cell);
            if unexplained {
                comma_cells[i] += 1;
            }
            let t = if v.is_none() && !cell.is_empty() && !unexplained { time_cell(cell) } else { None };
            match (v, t) {
                (Some(_), _) => {}
                _ if unexplained => {}
                (None, Some((_, dated))) => {
                    clock_cells[i] += 1;
                    clock_dated[i] |= dated;
                }
                (None, None) if !cell.is_empty() => text_cells[i] += 1,
                _ => {}
            }
            if v.is_some() && nums[i].is_none() {
                nums[i] = Some(vec![f64::NAN; n]);
            }
            if let Some(c) = &mut nums[i] {
                c.push(v.unwrap_or(f64::NAN));
            }
            if t.is_some() && clocks[i].is_none() {
                clocks[i] = Some(vec![f64::NAN; n]);
            }
            if let Some(c) = &mut clocks[i] {
                c.push(t.map_or(f64::NAN, |t| t.0));
            }
            // Text, for a column that may turn out to hold names.
            let text = !cell.is_empty() && v.is_none() && t.is_none() && !unexplained;
            if text && texts[i].is_none() {
                texts[i] = Some(Levels { codes: vec![f64::NAN; n], ..Default::default() });
            }
            if let Some(l) = &mut texts[i] {
                l.push(text.then_some(cell));
            }
            // Integers too big for an f64, kept exactly.
            if v.is_some_and(|x| x.abs() >= 2f64.powi(53)) || big[i].is_some() {
                let col = big[i].get_or_insert_with(|| vec![None; n]);
                col.push(cell.parse().ok());
            }
        }
        n += 1;
    }
    anyhow::ensure!(n > 0, "the file has a header but no rows");

    let mut warnings = Vec::new();
    let mut fields: Vec<Field> = Vec::new();
    let mut dropped = Vec::new();
    let mut with_commas = Vec::new();
    let mut too_varied = Vec::new();
    for i in 0..width {
        let (label, unit) = if has_header { name_and_unit(&head_cells[i]) } else { (format!("col{}", i + 1), None) };
        let numbers = nums[i].iter().flatten().filter(|x| x.is_finite()).count();
        if comma_cells[i] > 0 {
            with_commas.push(if label.is_empty() { format!("column {}", i + 1) } else { label.clone() });
        }
        let mut unit = unit;
        let (values, clock, levels) = if clock_cells[i] > 0 && clock_cells[i] >= (numbers + text_cells[i]) * 9 {
            // Dates and times. Without a date, a step back of over 12 h is midnight.
            let mut v = clocks[i].take().unwrap_or_default();
            if !clock_dated[i] {
                let mut add = 0.0;
                let mut prev = f64::NAN;
                for x in v.iter_mut().filter(|x| x.is_finite()) {
                    if *x + add < prev - 43200.0 {
                        add += 86400.0;
                    }
                    *x += add;
                    prev = *x;
                }
            }
            unit = Some("s".into());
            (v, true, None)
        } else if numbers + comma_cells[i] > 0 && text_cells[i] <= (numbers + comma_cells[i]) / 10 {
            // (numbers with commas count: kept, as gaps, until the user says what they are)
            (nums[i].take().unwrap_or_else(|| vec![f64::NAN; n]), false, None)
        } else if text_cells[i] > 0 {
            // Text: discrete values, numbered in order of appearance, if there are few.
            let Some(l) = texts[i].take().filter(|l| !l.over) else {
                too_varied.push(if label.is_empty() { format!("column {}", i + 1) } else { label });
                continue;
            };
            let pairs: Vec<(u32, &str)> = l.names.iter().enumerate().map(|(k, s)| (k as u32, s.as_str())).collect();
            (l.codes, false, Some(Arc::new(EnumTable::from_pairs(label.clone(), &pairs))))
        } else {
            dropped.push(if label.is_empty() { format!("column {}", i + 1) } else { label });
            continue;
        };
        let mut name = identifier(&label, i);
        let base = name.clone();
        let mut k = 2;
        while fields.iter().any(|f| f.meta.name == name) {
            name = format!("{base}_{k}");
            k += 1;
        }
        let exact = if clock || levels.is_some() { None } else { big[i].take() };
        fields.push(Field { meta: FieldMeta { name, unit, mult: None, kind: 'd' }, values, exact, clock, levels });
    }
    anyhow::ensure!(fields.iter().any(|f| f.levels.is_none()), "no column of numbers");
    if !dropped.is_empty() {
        warnings.push(format!("Skipped empty columns: {}", dropped.join(", ")));
    }
    if !too_varied.is_empty() {
        warnings.push(format!(
            "Skipped text columns with more than {MAX_LEVELS} different values: {}",
            too_varied.join(", ")
        ));
    }
    if ragged > 0 {
        warnings.push(format!("{ragged} row(s) had a different number of cells than the header"));
    }
    let has_commas = comma_cells.iter().any(|&c| c > 0);
    if !with_commas.is_empty() {
        warnings.push(format!(
            "Numbers with commas in {} were left out: say what the commas are under Info → Commas",
            with_commas.join(", ")
        ));
    }
    Ok(Parsed { fields, rows: n, warnings, skip, delimiter: delim, commas, has_commas, head })
}

/// The log: `parsed`'s columns, timed as `time` says or as guessed.
fn build(parsed: Arc<Parsed>, time: Option<&CsvTime>) -> anyhow::Result<Log> {
    let fields = &parsed.fields;
    let n = parsed.rows;
    let mut log = Log::new(LogFormat::Csv);
    log.warnings = parsed.warnings.clone();
    // The time column: as asked, else guessed.
    let chosen = time.and_then(|t| match &t.column {
        Some(c) => fields.iter().position(|f| &f.meta.name == c).map(|i| (Some(i), Some(t.unit))),
        None => Some((None, None)),
    });
    let (col, unit) = chosen.unwrap_or_else(|| {
        let timeable = |f: &&Field| f.levels.is_none();
        let named =
            fields.iter().position(|f| timeable(&f) && time_name(&f.meta.name, f.meta.unit.as_deref()).is_some());
        match named {
            Some(i) if fields[i].clock => (Some(i), Some(CsvTimeUnit::Seconds)),
            Some(i) => (Some(i), time_name(&fields[i].meta.name, fields[i].meta.unit.as_deref()).flatten()),
            None => match fields.iter().position(|f| f.clock) {
                Some(i) => (Some(i), Some(CsvTimeUnit::Seconds)),
                None if timeable(&&fields[0]) && never_down(&fields[0].values) => (Some(0), None),
                None => (None, None),
            },
        }
    });
    let (time, used) = match col {
        Some(i) => {
            let f = &fields[i];
            let v = &f.values;
            // From the earliest, so times start at 0 even when rows are out of order.
            let first = v.iter().copied().filter(|x| x.is_finite()).reduce(f64::min).unwrap_or(0.0);
            let unit = if f.clock { CsvTimeUnit::Seconds } else { unit.unwrap_or_else(|| unit_from_size(first)) };
            let scale = unit.scale();
            let epoch = is_epoch(first * scale);
            if epoch {
                log.utc_offset = Some(first * scale);
                log.utc_start = Some((first * scale).floor() as i64);
            }
            // Time since boot, as a flight log keeps it, keeps its values: a table exported
            // from a log lines up with that log.
            let t0 = if !epoch && !f.clock && boot_time(&f.meta.name) { 0.0 } else { first };
            // Whole numbers too big for an f64 to hold exactly (Unix ns, 1.8e18) lose up to
            // hundreds of ns as f64s: subtract the integers exactly. Only if every row with a
            // time is a whole number (not `…100.0`): else those rows would be lost, and the
            // float path keeps them all.
            let exact = f.exact.as_ref().filter(|_| t0.abs() >= 2f64.powi(53)).and_then(|ints| {
                if v.iter().zip(ints).any(|(x, i)| x.is_finite() && i.is_none()) {
                    return None;
                }
                let i0 = ints.iter().flatten().copied().min()?;
                Some(ints.iter().map(|x| x.map_or(f64::NAN, |x| (x as i128 - i0 as i128) as f64 * scale)).collect())
            });
            let time: Vec<f64> = match exact {
                Some(t) => t,
                None => v.iter().map(|x| (x - t0) * scale).collect(),
            };
            (time, CsvTime { column: Some(f.meta.name.clone()), unit })
        }
        None => ((0..n).map(|i| i as f64).collect(), CsvTime { column: None, unit: CsvTimeUnit::Seconds }),
    };

    // Rows without a time can't be placed.
    let keep: Vec<bool> = time.iter().map(|t| t.is_finite()).collect();
    let missing = keep.iter().filter(|k| !**k).count();
    if missing > 0 {
        log.warnings.push(format!("{missing} row(s) without a time were left out"));
    }
    let pick = |v: &[f64]| -> Vec<f64> {
        if missing == 0 {
            return v.to_vec();
        }
        v.iter().zip(&keep).filter(|(_, k)| **k).map(|(x, _)| *x).collect()
    };
    for f in fields.iter() {
        if let Some(t) = &f.levels {
            log.enums.insert((MESSAGE.into(), f.meta.name.clone()), t.clone());
        }
    }
    let table = MsgTable {
        name: MESSAGE.into(),
        base: MESSAGE.into(),
        instance: None,
        fields: fields.iter().map(|f| f.meta.clone()).collect(),
        columns: fields.iter().map(|f| Column::Num(pick(&f.values))).collect(),
        time: pick(&time),
    };
    let how = match &used.column {
        Some(c) => format!("times from column {c}, in {}", used.unit.label()),
        None => "times are row numbers (one second a row)".into(),
    };
    log.docs.insert((MESSAGE.into(), String::new()), format!("The columns of a CSV file; {how}"));
    log.messages.insert(MESSAGE.into(), table);
    log.csv = Some(CsvOptions {
        time: Some(used),
        skip: Some(parsed.skip),
        delimiter: Some(parsed.delimiter),
        commas: parsed.commas,
    });
    // Not `finalize`: its time range leaves out time 0 (unset in a flight log, the first
    // row here) and sparse rows far from the rest (corrupt there, a slow logger here).
    log.sort_tables();
    let t = &log.messages[MESSAGE].time;
    if let (Some(&lo), Some(&hi)) = (t.first(), t.last()) {
        (log.t_min, log.t_max) = (lo, hi);
    }
    log.retained = Some(parsed as Arc<dyn std::any::Any + Send + Sync>);
    Ok(log)
}

fn number(s: &str, commas: Option<CsvCommas>) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(v) = s.parse::<f64>() {
        return Some(v);
    }
    if !s.contains(',') {
        return None;
    }
    match commas? {
        CsvCommas::Decimal => s.replace('.', "").replace(',', ".").parse().ok(),
        CsvCommas::Thousands => s.replace(',', "").parse().ok(),
        CsvCommas::Text => None,
    }
}

/// A number written with commas, as a decimal mark or between thousands.
fn comma_number(s: &str) -> bool {
    let s = s.trim();
    s.contains(',')
        && s.bytes().any(|b| b.is_ascii_digit())
        && (number(s, Some(CsvCommas::Decimal)).is_some() || number(s, Some(CsvCommas::Thousands)).is_some())
}

/// A header cell as a field name and unit: `Thrust (g)` → (`Thrust`, `g`).
fn name_and_unit(cell: &str) -> (String, Option<String>) {
    let cell = cell.trim();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(body) = cell.strip_suffix(close) {
            if let Some(i) = body.rfind(open) {
                let unit = body[i + 1..].trim();
                let name = body[..i].trim();
                if !unit.is_empty() && !name.is_empty() {
                    return (name.to_string(), Some(unit.to_string()));
                }
            }
        }
    }
    (cell.to_string(), None)
}

/// A field name an expression can use: letters, digits and `_`, not starting with a digit.
fn identifier(name: &str, i: usize) -> String {
    let mut s = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch);
        } else if !s.ends_with('_') {
            s.push('_');
        }
    }
    let s = s.trim_matches('_').to_string();
    if s.is_empty() {
        format!("col{}", i + 1)
    } else if s.starts_with(|c: char| c.is_ascii_digit()) {
        format!("c{s}")
    } else {
        s
    }
}

/// A time unit a name or unit label spells: `ms`, `usec`, `µs`, `s`, …
fn unit_word(w: &str) -> Option<CsvTimeUnit> {
    Some(match w.to_ascii_lowercase().as_str() {
        "s" | "sec" | "secs" | "second" | "seconds" => CsvTimeUnit::Seconds,
        "ms" | "msec" | "millis" | "milliseconds" => CsvTimeUnit::Millis,
        "us" | "µs" | "μs" | "usec" | "micros" | "microseconds" => CsvTimeUnit::Micros,
        "ns" | "nsec" | "nanos" | "nanoseconds" => CsvTimeUnit::Nanos,
        _ => return None,
    })
}

/// Whether a field reads as a time, and the unit its name or label gives, if any.
fn time_name(name: &str, unit: Option<&str>) -> Option<Option<CsvTimeUnit>> {
    let lower = name.to_ascii_lowercase();
    let from_label = unit.and_then(unit_word);
    for stem in ["datetime", "date", "timestamp", "time", "elapsed", "t"] {
        let Some(rest) = lower.strip_prefix(stem) else { continue };
        let rest = rest.trim_start_matches('_');
        // `time`, `Time (ms)`, `TimeUS`, `time_ms`, `timestamp_us`; not `throttle`.
        if rest.is_empty() {
            return Some(from_label);
        }
        if let Some(u) = unit_word(rest) {
            return Some(Some(u));
        }
        if stem != "t" {
            // `time_boot`, `time_boot_ms` (MAVLink), `time_since_boot_us`, `time_unix`, …
            for word in ["since_boot", "boot", "unix", "utc"] {
                if let Some(after) = rest.strip_prefix(word) {
                    let after = after.trim_start_matches('_');
                    if after.is_empty() {
                        return Some(from_label);
                    }
                    if let Some(u) = unit_word(after) {
                        return Some(Some(u));
                    }
                }
            }
        }
    }
    matches!(lower.as_str(), "seconds" | "sec" | "secs").then_some(Some(CsvTimeUnit::Seconds))
}

/// Whether a column's name says it holds time since boot: ArduPilot's `TimeUS` and
/// `TimeMS` (as its logs, `strake-dump` and Rows' Export CSV write them), and the names
/// [`time_name`] reads as time since boot in any unit: MAVLink's `time_boot_ms`,
/// `time_since_boot_us`, …
fn boot_time(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(lower.as_str(), "timeus" | "timems") {
        return true;
    }
    let Some(rest) = lower.strip_prefix("time") else { return false };
    let rest = rest.trim_start_matches('_');
    ["since_boot", "boot"].iter().any(|w| {
        rest.strip_prefix(w).is_some_and(|after| {
            let after = after.trim_start_matches('_');
            after.is_empty() || unit_word(after).is_some()
        })
    })
}

/// The unit of times from their size: as Unix epoch times in s, ms, µs or ns if they are
/// that big, else seconds.
fn unit_from_size(first: f64) -> CsvTimeUnit {
    let a = first.abs();
    if a >= 1e18 {
        CsvTimeUnit::Nanos
    } else if a >= 1e15 {
        CsvTimeUnit::Micros
    } else if a >= 1e12 {
        CsvTimeUnit::Millis
    } else {
        CsvTimeUnit::Seconds
    }
}

/// Whether a time in seconds is a Unix epoch time (2001 to 2286).
fn is_epoch(secs: f64) -> bool {
    (1e9..1e10).contains(&secs)
}

fn never_down(v: &[f64]) -> bool {
    let finite: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    finite.len() >= 2 && finite.windows(2).all(|w| w[1] >= w[0]) && finite.last() > finite.first()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Log {
        parse_bytes(s.as_bytes(), None).unwrap()
    }

    fn time_of(l: &Log) -> CsvTime {
        l.csv.as_ref().unwrap().time.clone().unwrap()
    }

    fn with_time(s: &str, time: CsvTime) -> Log {
        parse_bytes(s.as_bytes(), Some(&CsvOptions { time: Some(time), ..Default::default() })).unwrap()
    }

    #[test]
    fn headerless_with_a_text_column_keeps_its_first_row() {
        let l = parse("0.0,12.3,OK\n1.0,12.5,OK\n2.0,12.4,LOW\n");
        assert_eq!(col(&l, "col2"), [12.3, 12.5, 12.4]);
        // a real header over text and numbers is still a header
        let l = parse("time,state,v\n0,OK,1\n1,OK,2\n");
        assert_eq!(col(&l, "v"), [1.0, 2.0]);
    }

    #[test]
    fn out_of_order_rows_start_at_zero() {
        let l = parse("time,v\n5,1\n3,2\n4,3\n");
        assert_eq!((l.t_min, l.t_max), (0.0, 2.0));
        assert_eq!(col(&l, "v"), [2.0, 3.0, 1.0]);
    }

    #[test]
    fn unix_nanoseconds_keep_their_precision() {
        let l = parse("timestamp_ns,v\n1790000000000000001,1\n1790000000000000101,2\n1790000000000001001,3\n");
        let t = &l.messages["CSV"].time;
        assert!((t[1] - 100e-9).abs() < 1e-15, "{t:?}");
        assert!((t[2] - 1000e-9).abs() < 1e-15, "{t:?}");
        // a row written as a float keeps its place: all rows, at float precision
        let l = parse("timestamp_ns,v\n1790000000000000000,1\n1790000000000000100.0,2\n1790000000001000000,3\n");
        let t = &l.messages["CSV"].time;
        assert_eq!(t.len(), 3, "{t:?}");
        assert!((t[2] - 1e-3).abs() < 1e-6, "{t:?}");
    }

    #[test]
    fn indented_comments_and_decimal_commas_with_tabs() {
        let s = "  # exported by a bench tool\ntime\tthrust\n0\t1,5\n1\t2,25\n";
        let l = with_commas(s, CsvCommas::Decimal);
        assert_eq!(col(&l, "thrust"), [1.5, 2.25]);
    }

    fn with_commas(s: &str, commas: CsvCommas) -> Log {
        parse_bytes(s.as_bytes(), Some(&CsvOptions { commas: Some(commas), ..Default::default() })).unwrap()
    }

    #[test]
    fn commas_in_numbers_wait_for_the_user() {
        let s = "time\tA\tB\n0\t1,5\t1.5\n1\t1,500\t2.5\n2\t3\t3.5\n";
        // Not said: gaps, a notice, and the column is still numbers (not text).
        let only = parse("time\tC\n0\t1,5\n1\t2,5\n");
        assert!(col(&only, "C").iter().all(|v| v.is_nan()), "kept, as gaps");
        let l = parse(s);
        let a = col(&l, "A");
        assert!(a[0].is_nan() && a[1].is_nan());
        assert_eq!(a[2], 3.0);
        assert!(!l.enums.contains_key(&("CSV".to_string(), "A".to_string())));
        assert!(l.warnings.iter().any(|w| w.contains("commas in A")), "{:?}", l.warnings);
        assert!(parsed(&l).unwrap().has_commas);
        assert_eq!(col(&l, "B"), [1.5, 2.5, 3.5]);
        // Said.
        assert_eq!(col(&with_commas(s, CsvCommas::Decimal), "A"), [1.5, 1.5, 3.0]);
        assert_eq!(col(&with_commas(s, CsvCommas::Thousands), "A"), [15.0, 1500.0, 3.0]);
        assert_eq!(number("1.234,5", Some(CsvCommas::Decimal)), Some(1234.5));
        assert_eq!(number("1,234.5", Some(CsvCommas::Thousands)), Some(1234.5));
        let l = with_commas(s, CsvCommas::Text);
        assert!(l.warnings.iter().all(|w| !w.contains("commas")));
        assert_eq!(l.csv.as_ref().unwrap().commas, Some(CsvCommas::Text));
        // Quoted, in a comma-separated file, the same.
        let l = with_commas("time,v\n0,\"1,5\"\n1,\"2,5\"\n", CsvCommas::Decimal);
        assert_eq!(col(&l, "v"), [1.5, 2.5]);
    }
    fn col(l: &Log, f: &str) -> Vec<f64> {
        l.field(&format!("CSV.{f}")).unwrap().1.to_vec()
    }
    fn names(l: &Log) -> Vec<String> {
        l.messages["CSV"].fields.iter().map(|f| f.name.clone()).collect()
    }

    #[test]
    fn header_units_and_time_in_ms() {
        let l = parse("Time (ms),Thrust (g),Current [A],Note\n1000,10,1.5,ok\n1020,12,1.6,\n1040,14,1.7,x\n");
        assert_eq!(names(&l), ["Time", "Thrust", "Current", "Note"]);
        assert_eq!(l.messages["CSV"].fields[1].unit.as_deref(), Some("g"));
        let t = &l.messages["CSV"].time;
        assert!((t[1] - 0.02).abs() < 1e-12 && (t[2] - 0.04).abs() < 1e-12, "{t:?}");
        assert_eq!(time_of(&l), CsvTime { column: Some("Time".into()), unit: CsvTimeUnit::Millis });
        assert_eq!(col(&l, "Thrust"), [10.0, 12.0, 14.0]);
        // A text column: discrete values, named.
        let note = col(&l, "Note");
        assert_eq!((note[0], note[2]), (0.0, 1.0));
        assert!(note[1].is_nan());
        let names = &l.enums[&("CSV".to_string(), "Note".to_string())];
        assert_eq!(names.entry(1.0).map(|v| v.name.as_str()), Some("x"));
        assert!(l.utc_offset.is_none());
    }

    #[test]
    fn delimiters_quotes_and_decimal_commas() {
        let l = with_commas("t;\"Speed; fwd\";Volts\n0;1,5;12\n0,5;2,5;11,9\n", CsvCommas::Decimal);
        assert_eq!(names(&l), ["t", "Speed_fwd", "Volts"]);
        assert_eq!(col(&l, "Speed_fwd"), [1.5, 2.5]);
        assert_eq!(l.messages["CSV"].time, [0.0, 0.5]);
        let tabs = parse("time\tA\n0\t1\n1\t2\n");
        assert_eq!(col(&tabs, "A"), [1.0, 2.0]);
        let spaces = parse("time   A  B\n0  1 2\n1  3 4\n");
        assert_eq!(col(&spaces, "B"), [2.0, 4.0]);
        let quoted = parse("time,\"say \"\"hi\"\"\"\n0,1\n");
        assert_eq!(names(&quoted), ["time", "say_hi"]);
    }

    #[test]
    fn time_guesses() {
        // TimeUS, as strake-dump writes it: time since boot, kept, so it lines up with the log
        let l = parse("TimeUS,Roll\n39600000,1\n39700000,2\n");
        assert_eq!(time_of(&l).unit, CsvTimeUnit::Micros);
        // µs times as the DataFlash reader scales TimeUS, so the rows meet the log's exactly
        let us = |x: f64| x * 1e-6;
        assert_eq!(l.messages["CSV"].time, [us(39600000.0), us(39700000.0)]);
        assert_eq!((l.t_min, l.t_max), (us(39600000.0), us(39700000.0)));
        // MAVLink's time since boot, in ms by its name
        let l = parse("time_boot_ms,v\n1500,1\n2500,2\n");
        assert_eq!(time_of(&l).unit, CsvTimeUnit::Millis);
        assert_eq!(l.messages["CSV"].time, [1500.0 * 1e-3, 2500.0 * 1e-3]);
        // any name read as time since boot keeps its values, in the unit its name gives
        for (name, scale) in
            [("time_since_boot_us", 1e-6), ("time_since_boot_ms", 1e-3), ("time_boot_s", 1.0), ("time_boot_ns", 1e-9)]
        {
            let l = parse(&format!("{name},v\n1500,1\n2500,2\n"));
            assert_eq!(l.messages["CSV"].time, [1500.0 * scale, 2500.0 * scale], "{name}");
        }
        // other times start at 0, Unix time and a unit word alone too
        for name in ["time_unix_ms", "time_ms"] {
            let l = parse(&format!("{name},v\n1500,1\n2500,2\n"));
            assert_eq!(l.messages["CSV"].time[0], 0.0, "{name}");
        }
        let l = parse("time,v\n39.6,1\n39.7,2\n");
        assert!((l.messages["CSV"].time[1] - 0.1).abs() < 1e-9);
        // epoch seconds: wall-clock time
        let l = parse("timestamp,v\n1734800000.5,1\n1734800001.5,2\n");
        assert_eq!(time_of(&l).unit, CsvTimeUnit::Seconds);
        assert_eq!(l.utc_offset, Some(1734800000.5));
        // epoch ms with an unhelpful name
        let l = parse("stamp,v\n1734800000500,1\n1734800001500,2\n");
        assert_eq!(time_of(&l), CsvTime { column: Some("stamp".into()), unit: CsvTimeUnit::Millis });
        assert_eq!(l.messages["CSV"].time, [0.0, 1.0]);
        // no time-like column, first column goes down: row numbers
        let l = parse("a,b\n3,1\n2,2\n5,3\n");
        assert_eq!(time_of(&l).column, None);
        assert_eq!(l.messages["CSV"].time, [0.0, 1.0, 2.0]);
        // not a time: throttle starts with t
        assert!(time_name("throttle", None).is_none());
        assert!(time_name("status", None).is_none());
        assert_eq!(time_name("time_since_boot", Some("ms")), Some(Some(CsvTimeUnit::Millis)));
        // no header
        let l = parse("0,5\n1,6\n");
        assert_eq!(names(&l), ["col1", "col2"]);
        assert_eq!(time_of(&l).column.as_deref(), Some("col1"));
    }

    #[test]
    fn time_range_from_the_first_row_however_sparse() {
        // one row an hour, out of order
        let l = parse("time,v\n0,1\n7200,3\n3600,2\n");
        assert_eq!((l.t_min, l.t_max), (0.0, 7200.0));
        assert_eq!(col(&l, "v"), [1.0, 2.0, 3.0]);
        assert!(l.warnings.iter().any(|w| w.contains("out-of-order")));
    }

    #[test]
    fn a_chosen_time_column_and_unit() {
        let s = "a,b\n10,100\n20,200\n";
        let pick = CsvTime { column: Some("b".into()), unit: CsvTimeUnit::Millis };
        let l = with_time(s, pick.clone());
        assert_eq!(l.messages["CSV"].time, [0.0, 0.1]);
        assert_eq!(time_of(&l), pick);
        let rows = CsvTime { column: None, unit: CsvTimeUnit::Seconds };
        let l = with_time(s, rows.clone());
        assert_eq!(l.messages["CSV"].time, [0.0, 1.0]);
        // The same, without the file: from what the first read kept.
        let first = parse(s);
        let again = retime(&first, &pick).unwrap().unwrap();
        assert_eq!(again.messages["CSV"].time, [0.0, 0.1]);
        assert_eq!(time_of(&again), pick);
        assert_eq!(retime(&again, &rows).unwrap().unwrap().messages["CSV"].time, [0.0, 1.0]);
        assert!(retime(&Log::new(LogFormat::DataFlashBin), &rows).is_none());
    }

    #[test]
    fn rows_without_time_and_bad_files() {
        let l = parse("time,v\n0,1\n,2\n2,3\n");
        assert_eq!(col(&l, "v"), [1.0, 3.0]);
        assert!(l.warnings.iter().any(|w| w.contains("without a time")));
        assert!(parse_bytes(b"", None).is_err());
        assert!(parse_bytes(b"a,b\n", None).is_err());
        assert!(parse_bytes(b"name,place\nx,y\n", None).is_err());
        // names made usable, and kept apart
        let l = parse("1st,a b,a-b,,x\n0,1,2,3,4\n");
        assert_eq!(names(&l), ["c1st", "a_b", "a_b_2", "col4", "x"]);
    }

    #[test]
    fn dates_and_times() {
        // ISO 8601 with a zone; the date gives wall-clock time
        let l = parse("date,v\n2026-12-22T10:20:30.5Z,1\n2026-12-22T10:20:31.5Z,2\n2026-12-22T11:20:31.5+01:00,3\n");
        assert_eq!(time_of(&l), CsvTime { column: Some("date".into()), unit: CsvTimeUnit::Seconds });
        assert_eq!(l.messages["CSV"].time, [0.0, 1.0, 1.0]);
        let utc = l.utc_offset.unwrap();
        assert_eq!(utc, 1_797_934_830.5, "2026-12-22 10:20:30.5 UTC");
        // with a space, and no zone: UTC
        let l = parse("when,v\n2026-12-22 10:20:30,1\n2026-12-22 10:20:40,2\n");
        assert_eq!(l.messages["CSV"].time, [0.0, 10.0]);
        assert!(l.utc_offset.is_some());
        // a time of day only, across midnight
        let l = parse("clock,v\n23:59:59,1\n00:00:01,2\n");
        assert_eq!(l.messages["CSV"].time, [0.0, 2.0]);
        assert!(l.utc_offset.is_none());
        // not times
        assert_eq!(time_cell("12.5"), None);
        // Text with a colon and a dash, its letters of more than one byte.
        for text in ["Modus: Auto-Tür", "Modus: Auto-aé1", "10:00+ü0", "2026-01-01T10:00-é00", "État: prêt-à-voler"]
        {
            assert_eq!(time_cell(text), None, "{text}");
        }
        assert_eq!(time_cell("25:00"), None);
        assert_eq!(time_cell("2026-13-01"), None);
        assert_eq!(time_cell("1:02"), Some((3720.0, false)));
        assert_eq!(time_cell("10:00+02:00"), Some((8.0 * 3600.0, false)), "offsets give UTC");
        let l = parse("2026-12-22T10:20:30Z,5\n");
        assert_eq!(col(&l, "col2"), [5.0], "one row with a date has no header");
        // no calendar rollover, no malformed offsets
        for bad in [
            "2025-02-29",
            "2026-04-31",
            "2026-+1-01",
            "2026-01-01T10:00+05:3",
            "2026-01-01T10:00+05abc",
            "2026-01-01T10:00+99:99",
        ] {
            assert_eq!(time_cell(bad), None, "{bad}");
        }
        assert!(time_cell("2024-02-29").is_some());
        assert_eq!(time_cell("2026-01-01T10:00+0530"), time_cell("2026-01-01T10:00+05:30"));
        // short slash dates, with a time
        assert_eq!(time_cell("2026/1/2 10:20"), time_cell("2026-01-02T10:20"));
        assert!(time_cell("2026/1/2 10:20").is_some());
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
    }

    #[test]
    fn spaces_keep_quotes_together() {
        let l = parse("time  \"a b\"  v\n0  x  1\n1  y  2\n");
        assert_eq!(names(&l), ["time", "a_b", "v"]);
        assert_eq!(col(&l, "v"), [1.0, 2.0]);
    }

    #[test]
    fn quoted_line_breaks_skipped_lines_and_a_chosen_delimiter() {
        let l = parse("time,note,v\n0,\"two\nlines\",1\n1,\"one\",2\n");
        assert_eq!(col(&l, "v"), [1.0, 2.0]);
        let names = &l.enums[&("CSV".to_string(), "note".to_string())];
        assert_eq!(names.entry(0.0).map(|v| v.name.as_str()), Some("two\nlines"));
        // a preamble to skip, then semicolons read as asked
        let s = "Bench run 7\nOperator: x, y\ntime;v\n0;1,5\n1;2,5\n";
        let opts = CsvOptions {
            skip: Some(2),
            delimiter: Some(CsvDelimiter::Semicolon),
            time: None,
            commas: Some(CsvCommas::Decimal),
        };
        let l = parse_bytes(s.as_bytes(), Some(&opts)).unwrap();
        assert_eq!(col(&l, "v"), [1.5, 2.5]);
        let used = l.csv.as_ref().unwrap();
        assert_eq!((used.skip, used.delimiter), (Some(2), Some(CsvDelimiter::Semicolon)));
        // the same, found: the preamble doesn't have the table's delimiters
        let l = with_commas(s, CsvCommas::Decimal);
        assert_eq!(col(&l, "v"), [1.5, 2.5]);
        let used = l.csv.as_ref().unwrap();
        assert_eq!((used.skip, used.delimiter), (Some(2), Some(CsvDelimiter::Semicolon)));
        // a blank line in the preamble counts as a line to skip
        let l = parse("Title\n\ntime,v\n0,1\n1,2\n");
        assert_eq!(l.csv.as_ref().unwrap().skip, Some(2));
        assert_eq!(col(&l, "v"), [1.0, 2.0]);
        // quoted line breaks don't upset finding the delimiter or the preamble
        let l = parse("Bench run 7\ntime;note;v\n0;\"a\nb\nc\nd\";1\n1;\"e\nf\ng\";2\n2;x;3\n");
        assert_eq!(col(&l, "v"), [1.0, 2.0, 3.0]);
        assert_eq!(l.csv.as_ref().unwrap().skip, Some(1));
        // CRLF line ends
        let l = parse("time,v\r\n0,1\r\n1,2\r\n");
        assert_eq!(col(&l, "v"), [1.0, 2.0]);
    }

    #[test]
    fn many_different_texts_are_left_out() {
        let mut s = String::from("time,id,v\n");
        for i in 0..300 {
            s.push_str(&format!("{i},row{i},{i}\n"));
        }
        let l = parse(&s);
        assert_eq!(names(&l), ["time", "v"]);
        assert!(l.warnings.iter().any(|w| w.contains("id")), "{:?}", l.warnings);
    }
}
