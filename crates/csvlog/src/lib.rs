//! Read a CSV file of numbers (from a thrust stand, an oscilloscope, a script) as a log of
//! one message, `CSV`, so it can be plotted beside a flight log and lined up with it.
//!
//! - The delimiter is found from the header: comma, semicolon, tab, `|`, or runs of spaces.
//!   With semicolons, a decimal comma (`1,5`) reads as a decimal point.
//! - The first line is a header unless every cell in it is a number. A unit in the header,
//!   `Thrust (g)` or `Thrust [g]`, becomes the field's unit; names become identifiers
//!   (`Thrust`), so expressions read `CSV.Thrust`.
//! - Columns that are mostly not numbers are left out, with a warning.
//! - Times come from the column named like a time (`time`, `Time (ms)`, `timestamp`,
//!   `TimeUS`), else from the first column if it never goes down, else from the row
//!   number. The unit is read from the name, else from the size of the values (Unix
//!   epoch seconds, ms, µs or ns), else taken as seconds. Times start at 0 at the first
//!   row; epoch times also give the log its wall-clock time. A [`CsvTime`] chooses instead.

use logcore::{Column, CsvTime, CsvTimeUnit, FieldMeta, Log, LogFormat, MsgTable};
use std::path::Path;

/// The one message a CSV file's columns go in.
pub const MESSAGE: &str = "CSV";

pub fn parse_file(path: &Path, time: Option<&CsvTime>) -> anyhow::Result<Log> {
    let bytes = std::fs::read(path)?;
    let mut log = parse_bytes(&bytes, time)?;
    log.path = Some(path.to_path_buf());
    log.file_size = bytes.len() as u64;
    Ok(log)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Delim {
    Char(u8),
    Spaces,
}

/// The cells of one line. Quotes (`"a, b"`, `""` for a quote) are honored for a delimiter
/// character.
fn split(line: &str, d: Delim) -> Vec<String> {
    let Delim::Char(c) = d else {
        return line.split_whitespace().map(str::to_string).collect();
    };
    let c = c as char;
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            x if x == c && !quoted => out.push(std::mem::take(&mut cell).trim().to_string()),
            x => cell.push(x),
        }
    }
    out.push(cell.trim().to_string());
    out
}

/// The delimiter the header uses most (outside quotes), or spaces when it has none.
fn sniff(header: &str) -> Delim {
    let mut quoted = false;
    let mut counts = [0usize; 4];
    const CANDIDATES: [u8; 4] = *b",;\t|";
    for b in header.bytes() {
        if b == b'"' {
            quoted = !quoted;
        } else if !quoted {
            if let Some(i) = CANDIDATES.iter().position(|&c| c == b) {
                counts[i] += 1;
            }
        }
    }
    match (0..4).max_by_key(|&i| (counts[i], std::cmp::Reverse(i))) {
        Some(i) if counts[i] > 0 => Delim::Char(CANDIDATES[i]),
        _ => Delim::Spaces,
    }
}

fn number(s: &str, decimal_comma: bool) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    s.parse::<f64>().ok().or_else(|| decimal_comma.then(|| s.replace(',', ".").parse().ok()).flatten())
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
    for stem in ["timestamp", "time", "elapsed", "t"] {
        let Some(rest) = lower.strip_prefix(stem) else { continue };
        let rest = rest.trim_start_matches('_');
        // `time`, `Time (ms)`, `TimeUS`, `time_ms`, `timestamp_us`; not `throttle`.
        if rest.is_empty() {
            return Some(from_label);
        }
        if let Some(u) = unit_word(rest) {
            return Some(Some(u));
        }
        if stem != "t" && matches!(rest, "boot" | "since_boot" | "unix" | "utc") {
            return Some(from_label);
        }
    }
    matches!(lower.as_str(), "seconds" | "sec" | "secs").then_some(Some(CsvTimeUnit::Seconds))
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

pub fn parse_bytes(bytes: &[u8], time: Option<&CsvTime>) -> anyhow::Result<Log> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut lines =
        text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).peekable();
    let first = lines.next().ok_or_else(|| anyhow::anyhow!("the file has no rows"))?;
    let delim = sniff(first);
    // A decimal comma can't be told from a delimiter in comma-separated files only.
    let decimal_comma = delim != Delim::Char(b',');
    let head = split(first, delim);
    // A header: some column whose first cell is text over a number below it. (Text over
    // text is a text column, as likely in a headerless file.) With one row, any text.
    let has_header = match lines.peek() {
        Some(next) => {
            let below = split(next, delim);
            head.iter()
                .zip(&below)
                .any(|(h, b)| number(h, decimal_comma).is_none() && number(b, decimal_comma).is_some())
        }
        None => !head.iter().all(|c| number(c, decimal_comma).is_some()),
    };
    let width = head.len();
    anyhow::ensure!(width >= 1, "the file has no columns");

    let mut cols: Vec<Vec<f64>> = vec![Vec::new(); width];
    let mut text_cells = vec![0usize; width];
    let mut ragged = 0usize;
    let rows = if has_header { None } else { Some(first) };
    // The rows' lines, to read a time column again exactly (see below).
    let mut row_lines: Vec<&str> = Vec::new();
    for line in rows.into_iter().chain(lines) {
        row_lines.push(line);
        let cells = split(line, delim);
        if cells.len() != width {
            ragged += 1;
        }
        for (i, col) in cols.iter_mut().enumerate() {
            let cell = cells.get(i).map_or("", String::as_str);
            let v = number(cell, decimal_comma);
            if v.is_none() && !cell.trim().is_empty() {
                text_cells[i] += 1;
            }
            col.push(v.unwrap_or(f64::NAN));
        }
    }
    let n = cols.first().map_or(0, Vec::len);
    anyhow::ensure!(n > 0, "the file has a header but no rows");

    let mut log = Log::new(LogFormat::Csv);
    // Fields: the numeric columns, with unique identifiers.
    // With each field, its column in the file.
    let mut fields: Vec<(FieldMeta, Vec<f64>, usize)> = Vec::new();
    let mut dropped = Vec::new();
    for (i, col) in cols.into_iter().enumerate() {
        let (label, unit) = if has_header { name_and_unit(&head[i]) } else { (format!("col{}", i + 1), None) };
        let numbers = col.iter().filter(|x| x.is_finite()).count();
        if numbers == 0 || text_cells[i] > numbers / 10 {
            dropped.push(if label.is_empty() { format!("column {}", i + 1) } else { label });
            continue;
        }
        let mut name = identifier(&label, i);
        let base = name.clone();
        let mut k = 2;
        while fields.iter().any(|(f, _, _)| f.name == name) {
            name = format!("{base}_{k}");
            k += 1;
        }
        fields.push((FieldMeta { name, unit, mult: None, kind: 'd' }, col, i));
    }
    anyhow::ensure!(!fields.is_empty(), "no column of numbers");
    if !dropped.is_empty() {
        log.warnings.push(format!("Skipped non-numeric columns: {}", dropped.join(", ")));
    }
    if ragged > 0 {
        log.warnings.push(format!("{ragged} row(s) had a different number of cells than the header"));
    }

    // The time column: as asked, else guessed.
    let chosen = time.and_then(|t| match &t.column {
        Some(c) => fields.iter().position(|(f, _, _)| &f.name == c).map(|i| (Some(i), Some(t.unit))),
        None => Some((None, None)),
    });
    let (col, unit) = chosen.unwrap_or_else(|| {
        let named = fields.iter().position(|(f, _, _)| time_name(&f.name, f.unit.as_deref()).is_some());
        match named {
            Some(i) => (Some(i), time_name(&fields[i].0.name, fields[i].0.unit.as_deref()).flatten()),
            None if never_down(&fields[0].1) => (Some(0), None),
            None => (None, None),
        }
    });
    let (time, used) = match col {
        Some(i) => {
            let v = &fields[i].1;
            // From the earliest, so times start at 0 even when rows are out of order.
            let t0 = v.iter().copied().filter(|x| x.is_finite()).reduce(f64::min).unwrap_or(0.0);
            let unit = unit.unwrap_or_else(|| unit_from_size(t0));
            let scale = unit.scale();
            if is_epoch(t0 * scale) {
                log.utc_offset = Some(t0 * scale);
                log.utc_start = Some((t0 * scale).floor() as i64);
            }
            // Whole numbers too big for an f64 to hold exactly (Unix ns, 1.8e18) lose up to
            // hundreds of ns as f64s: read them again as integers and subtract exactly.
            let exact = (t0.abs() >= 2f64.powi(53)).then(|| {
                let ints: Vec<Option<i64>> = row_lines
                    .iter()
                    .map(|l| split(l, delim).get(fields[i].2).and_then(|c| c.trim().parse().ok()))
                    .collect();
                // Only if every row with a time is a whole number (not `…100.0`): else
                // those rows would be lost, and the float path keeps them all.
                if v.iter().zip(&ints).any(|(x, i)| x.is_finite() && i.is_none()) {
                    return None;
                }
                let i0 = ints.iter().flatten().copied().min()?;
                Some(
                    ints.iter()
                        .map(|x| x.map_or(f64::NAN, |x| (x as i128 - i0 as i128) as f64 * scale))
                        .collect::<Vec<f64>>(),
                )
            });
            let time: Vec<f64> = match exact.flatten() {
                Some(t) => t,
                None => v.iter().map(|x| (x - t0) * scale).collect(),
            };
            (time, CsvTime { column: Some(fields[i].0.name.clone()), unit })
        }
        None => ((0..n).map(|i| i as f64).collect(), CsvTime { column: None, unit: CsvTimeUnit::Seconds }),
    };

    // Rows without a time can't be placed.
    let keep: Vec<bool> = time.iter().map(|t| t.is_finite()).collect();
    let missing = keep.iter().filter(|k| !**k).count();
    if missing > 0 {
        log.warnings.push(format!("{missing} row(s) without a time were left out"));
    }
    let pick = |v: Vec<f64>| -> Vec<f64> {
        if missing == 0 {
            return v;
        }
        v.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(x, _)| x).collect()
    };
    let (metas, columns): (Vec<FieldMeta>, Vec<Column>) =
        fields.into_iter().map(|(m, v, _)| (m, Column::Num(pick(v)))).unzip();
    let table = MsgTable {
        name: MESSAGE.into(),
        base: MESSAGE.into(),
        instance: None,
        fields: metas,
        columns,
        time: pick(time),
    };
    let how = match &used.column {
        Some(c) => format!("times from column {c}, in {}", used.unit.label()),
        None => "times are row numbers (one second a row)".into(),
    };
    log.docs.insert((MESSAGE.into(), String::new()), format!("The columns of a CSV file; {how}"));
    log.messages.insert(MESSAGE.into(), table);
    log.csv_time = Some(used);
    // Not `finalize`: its time range leaves out time 0 (unset in a flight log, the first
    // row here) and sparse rows far from the rest (corrupt there, a slow logger here).
    log.sort_tables();
    let t = &log.messages[MESSAGE].time;
    if let (Some(&lo), Some(&hi)) = (t.first(), t.last()) {
        (log.t_min, log.t_max) = (lo, hi);
    }
    Ok(log)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Log {
        parse_bytes(s.as_bytes(), None).unwrap()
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
        let l = parse("  # exported by a bench tool\ntime\tthrust\n0\t1,5\n1\t2,25\n");
        assert_eq!(col(&l, "thrust"), [1.5, 2.25]);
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
        assert_eq!(names(&l), ["Time", "Thrust", "Current"]);
        assert_eq!(l.messages["CSV"].fields[1].unit.as_deref(), Some("g"));
        let t = &l.messages["CSV"].time;
        assert!((t[1] - 0.02).abs() < 1e-12 && (t[2] - 0.04).abs() < 1e-12, "{t:?}");
        assert_eq!(l.csv_time, Some(CsvTime { column: Some("Time".into()), unit: CsvTimeUnit::Millis }));
        assert_eq!(col(&l, "Thrust"), [10.0, 12.0, 14.0]);
        assert!(l.warnings.iter().any(|w| w.contains("Note")), "{:?}", l.warnings);
        assert!(l.utc_offset.is_none());
    }

    #[test]
    fn delimiters_quotes_and_decimal_commas() {
        let l = parse("t;\"Speed; fwd\";Volts\n0;1,5;12\n0,5;2,5;11,9\n");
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
        // TimeUS, as strake-dump writes it
        let l = parse("TimeUS,Roll\n39600000,1\n39700000,2\n");
        assert_eq!(l.csv_time.as_ref().unwrap().unit, CsvTimeUnit::Micros);
        assert!((l.messages["CSV"].time[1] - 0.1).abs() < 1e-9);
        // epoch seconds: wall-clock time
        let l = parse("timestamp,v\n1734800000.5,1\n1734800001.5,2\n");
        assert_eq!(l.csv_time.as_ref().unwrap().unit, CsvTimeUnit::Seconds);
        assert_eq!(l.utc_offset, Some(1734800000.5));
        // epoch ms with an unhelpful name
        let l = parse("stamp,v\n1734800000500,1\n1734800001500,2\n");
        assert_eq!(l.csv_time.as_ref().unwrap(), &CsvTime { column: Some("stamp".into()), unit: CsvTimeUnit::Millis });
        assert_eq!(l.messages["CSV"].time, [0.0, 1.0]);
        // no time-like column, first column goes down: row numbers
        let l = parse("a,b\n3,1\n2,2\n5,3\n");
        assert_eq!(l.csv_time.as_ref().unwrap().column, None);
        assert_eq!(l.messages["CSV"].time, [0.0, 1.0, 2.0]);
        // not a time: throttle starts with t
        assert!(time_name("throttle", None).is_none());
        assert!(time_name("status", None).is_none());
        assert_eq!(time_name("time_since_boot", Some("ms")), Some(Some(CsvTimeUnit::Millis)));
        // no header
        let l = parse("0,5\n1,6\n");
        assert_eq!(names(&l), ["col1", "col2"]);
        assert_eq!(l.csv_time.as_ref().unwrap().column.as_deref(), Some("col1"));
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
        let l = parse_bytes(s.as_bytes(), Some(&pick)).unwrap();
        assert_eq!(l.messages["CSV"].time, [0.0, 0.1]);
        assert_eq!(l.csv_time, Some(pick));
        let rows = CsvTime { column: None, unit: CsvTimeUnit::Seconds };
        let l = parse_bytes(s.as_bytes(), Some(&rows)).unwrap();
        assert_eq!(l.messages["CSV"].time, [0.0, 1.0]);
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
}
