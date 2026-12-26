//! Text DataFlash logs ("NAME, v1, v2, ..." per line), as produced by
//! Mission Planner or `mavlogdump.py --format text`-style converters.

use crate::{is_str, split_instances, Error, Fmt, Meta, Progress, PAR_COLUMNS_ROWS};
use logcore::offsets::Offsets;
use logcore::{Bytes, Column, ColumnSource, Log, LogFormat, MsgTable};
use rayon::prelude::*;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

/// Unit/multiplier ids are `B` fields: written as a decimal byte by most converters,
/// but some tools print the character itself.
fn id_char(v: &str) -> Option<char> {
    match v.parse::<u8>() {
        Ok(b) if b >= 32 => Some(b as char),
        _ => {
            let mut it = v.chars();
            let c = it.next()?;
            it.next().is_none().then_some(c)
        }
    }
}

/// A string field's text, read as the binary parser reads it: up to the first NUL.
fn unesc(v: &str) -> String {
    let b = crate::convert::unescape_str(v);
    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim_end().to_string()
}

/// A numeric field's text as the value a binary log holds for it: stored as the field's
/// type (`f` as an f32, `c` as hundredths in an i16, …) and read back as the binary parser
/// reads it, so a log reads the same as text and as binary. A value its type can't hold (a
/// converter that wrote more digits than the type has) keeps its text's value; one that
/// isn't a number is NaN.
fn number(ty: char, v: &str, buf: &mut Vec<u8>) -> f64 {
    buf.clear();
    match crate::convert::encode_field(buf, ty, v) {
        Ok(()) => crate::decode_num(ty, buf, 0),
        Err(_) => v.parse().unwrap_or(f64::NAN),
    }
}

/// An `a` field's text (`[1 2 3 …]`): its 32 values, NaN for any missing or not a number.
fn array(v: &str, out: &mut [f32]) {
    let inner = v.trim_start_matches('[').trim_end_matches(']');
    out.fill(f32::NAN);
    for (o, x) in out.iter_mut().zip(inner.split([' ', ',']).filter(|x| !x.is_empty())) {
        *o = x.parse().unwrap_or(f32::NAN);
    }
}

/// The line starting at byte `off`, without its line break (and as text, any bytes that
/// aren't UTF-8 replaced).
fn line_at(data: &[u8], off: usize) -> Cow<'_, str> {
    // A mapped file whose drive went away reads as zeros from there on: a search to the
    // end for each of its rows would take hours on a large log.
    if data.get(off) == Some(&0) {
        return Cow::Borrowed("");
    }
    let end = memchr::memchr(b'\n', &data[off..]).map_or(data.len(), |i| off + i);
    String::from_utf8_lossy(&data[off..end])
}

/// A record's name and the text after it (its fields).
fn split_name(line: &str) -> (&str, &str) {
    let (name, rest) = line.split_once(',').unwrap_or((line, ""));
    (name.trim(), rest)
}

/// Field `k` of a record's `nf` fields (`rest`, the text after its name), trimmed: the
/// last field takes the rest of the line, commas and all (a message's text). A field the
/// line stops short of (a definition ending at its name) is empty.
fn nth_field(rest: &str, nf: usize, k: usize) -> &str {
    rest.splitn(nf, ',').nth(k).map_or("", str::trim)
}

/// One table's lines, for its columns to be read from when first read.
struct TableIdx {
    fmt: Fmt,
    offs: Offsets,
    time: Vec<f64>,
}

/// A text log's table: its columns parsed from its lines the first time they are read.
struct TextSource {
    data: Bytes,
    fmt: Arc<Fmt>,
    offs: Offsets,
}

impl ColumnSource for TextSource {
    fn decode(&self, field: usize) -> Column {
        let data: &[u8] = (*self.data).as_ref();
        let (offs, nf, ty) = (&self.offs, self.fmt.format.len(), self.fmt.format[field]);
        let rows = offs.len();
        let par = rows > PAR_COLUMNS_ROWS;
        // Each row's field text, handed to `f` with a scratch buffer.
        fn each<T: Send>(
            rows: usize,
            par: bool,
            text: impl Fn(usize, &mut dyn FnMut(&str)) + Sync,
            f: impl Fn(&str, &mut Vec<u8>) -> T + Sync + Send,
        ) -> Vec<T> {
            let one = |buf: &mut Vec<u8>, i: usize| {
                let mut out = None;
                text(i, &mut |v| out = Some(f(v, buf)));
                out.unwrap()
            };
            if par {
                (0..rows).into_par_iter().map_init(Vec::new, one).collect()
            } else {
                let mut buf = Vec::new();
                (0..rows).map(|i| one(&mut buf, i)).collect()
            }
        }
        let text = |i: usize, f: &mut dyn FnMut(&str)| {
            let line = line_at(data, offs.get(i));
            let (_, rest) = split_name(line.trim());
            f(nth_field(rest, nf, field))
        };
        if is_str(ty) {
            Column::Str(each(rows, par, text, |v, _| unesc(v)))
        } else if ty == 'a' {
            // Into one buffer, not a vector per row.
            let mut out = vec![0f32; rows * 32];
            let fill = |(i, row): (usize, &mut [f32])| text(i, &mut |v| array(v, row));
            if par {
                out.par_chunks_exact_mut(32).enumerate().for_each(fill);
            } else {
                out.as_chunks_mut::<32>().0.iter_mut().enumerate().for_each(|(i, row)| fill((i, row)));
            }
            Column::Array { data: out, width: 32 }
        } else {
            Column::Num(each(rows, par, text, |v, buf| number(ty, v, buf)))
        }
    }

    /// Each line split once, for all of `fields`.
    fn decode_fields(&self, fields: &[usize]) -> Vec<Column> {
        if fields.len() < 2 {
            return fields.iter().map(|&f| self.decode(f)).collect();
        }
        let data: &[u8] = (*self.data).as_ref();
        let (offs, nf) = (&self.offs, self.fmt.format.len());
        let types: Vec<char> = fields.iter().map(|&f| self.fmt.format[f]).collect();
        let last = fields.iter().copied().max().unwrap_or(0);
        // Field k of a line goes to `want[k]`'s column.
        let mut want = vec![None; last + 1];
        for (o, &f) in fields.iter().enumerate() {
            want[f] = Some(o);
        }
        enum Out {
            Num(Vec<f64>),
            Str(Vec<String>),
            Array(Vec<f32>),
        }
        let rows_of = |range: std::ops::Range<usize>| -> Vec<Out> {
            let n = range.len();
            let mut out: Vec<Out> = types
                .iter()
                .map(|&ty| match ty {
                    _ if is_str(ty) => Out::Str(Vec::with_capacity(n)),
                    'a' => Out::Array(Vec::with_capacity(n * 32)),
                    _ => Out::Num(Vec::with_capacity(n)),
                })
                .collect();
            let mut buf = Vec::new();
            for i in range {
                let line = line_at(data, offs.get(i));
                let (_, rest) = split_name(line.trim());
                // As `nth_field` splits it: the last field takes the rest of the line.
                let mut parts = rest.splitn(nf, ',');
                for w in &want {
                    let v = parts.next().map_or("", str::trim);
                    let Some(o) = *w else { continue };
                    match &mut out[o] {
                        Out::Num(c) => c.push(number(types[o], v, &mut buf)),
                        Out::Str(c) => c.push(unesc(v)),
                        Out::Array(c) => {
                            let at = c.len();
                            c.resize(at + 32, 0.0);
                            array(v, &mut c[at..]);
                        }
                    }
                }
            }
            out
        };
        let rows = offs.len();
        let parts: Vec<Vec<Out>> = if rows > PAR_COLUMNS_ROWS {
            let chunk = PAR_COLUMNS_ROWS.max(1);
            (0..rows.div_ceil(chunk)).into_par_iter().map(|k| rows_of(k * chunk..((k + 1) * chunk).min(rows))).collect()
        } else {
            vec![rows_of(0..rows)]
        };
        // The parts' columns joined, in row order.
        let mut cols: Vec<Option<Out>> = (0..fields.len()).map(|_| None).collect();
        for part in parts {
            for (c, o) in cols.iter_mut().zip(part) {
                match (c.as_mut(), o) {
                    (None, o) => *c = Some(o),
                    (Some(Out::Num(a)), Out::Num(b)) => a.extend(b),
                    (Some(Out::Str(a)), Out::Str(b)) => a.extend(b),
                    (Some(Out::Array(a)), Out::Array(b)) => a.extend(b),
                    _ => unreachable!("a field's column is of one kind"),
                }
            }
        }
        cols.into_iter()
            .map(|c| match c.expect("a column per field") {
                Out::Num(v) => Column::Num(v),
                Out::Str(v) => Column::Str(v),
                Out::Array(data) => Column::Array { data, width: 32 },
            })
            .collect()
    }

    fn take(&self, idx: &[usize]) -> Arc<dyn ColumnSource> {
        Arc::new(TextSource { data: self.data.clone(), fmt: self.fmt.clone(), offs: self.offs.take(idx) })
    }

    /// Each row's field unescaped (`\xNN`, as [`crate::bin_to_text`] writes bytes that aren't
    /// printable), padded with zeros to the field's size as a binary log holds it.
    fn bytes(&self, field: usize) -> Option<Vec<Vec<u8>>> {
        let c = *self.fmt.format.get(field)?;
        if !is_str(c) {
            return None;
        }
        let data: &[u8] = (*self.data).as_ref();
        let (nf, sz) = (self.fmt.format.len(), crate::type_size(c)?);
        Some(
            self.offs
                .iter()
                .map(|o| {
                    let line = line_at(data, o);
                    let (_, rest) = split_name(line.trim());
                    let mut b = crate::convert::unescape_str(nth_field(rest, nf, field));
                    b.resize(b.len().max(sz), 0);
                    b
                })
                .collect(),
        )
    }
}

/// Parse a text log in memory: see [`parse_text_bytes`].
pub fn parse_text(data: &[u8]) -> Result<Log, Error> {
    parse_text_bytes(Arc::new(data.to_vec()), None)
}

/// Parse a text log's bytes, which the log keeps: opening finds each record's line and
/// time, and a field's values are parsed from its lines the first time something reads
/// them ([`Column::Lazy`]). Values read as a binary log holds them (see [`number`]).
/// `progress`, for a mapped file: how far through it the index has come.
pub(crate) fn parse_text_bytes(data: Bytes, progress: Option<&Progress>) -> Result<Log, Error> {
    let bytes: &[u8] = (*data).as_ref();
    let mut tables: HashMap<String, TableIdx> = HashMap::new();
    /// A table for `f`, unless its message already has one.
    fn define(tables: &mut HashMap<String, TableIdx>, order: &mut Vec<String>, f: Option<Fmt>) {
        let Some(f) = f else { return };
        if tables.contains_key(&f.name) {
            return;
        }
        order.push(f.name.clone());
        let offs = Offsets::Packed { lo: Vec::new(), starts: Vec::new() };
        tables.insert(f.name.clone(), TableIdx { fmt: f, offs, time: vec![] });
    }
    let mut order: Vec<String> = Vec::new();
    let mut meta = Meta::default();
    let mut last_time = 0.0;
    let mut bad = 0usize;
    let mut lines = 0usize;

    let mut pos = 0usize;
    while pos < bytes.len() {
        let start = pos;
        let end = memchr::memchr(b'\n', &bytes[pos..]).map_or(bytes.len(), |i| pos + i);
        pos = end + 1;
        lines += 1;
        if let Some(p) = progress.filter(|_| lines.is_multiple_of(1 << 18)) {
            p.reached(start as u64);
        }
        let text = String::from_utf8_lossy(&bytes[start..end]);
        let line = text.trim();
        if line.is_empty() {
            continue;
        }
        // A record of a type with no columns is its name alone.
        let (name, rest) = split_name(line);
        if name == "FMT" {
            let p: Vec<&str> = rest.split(',').map(str::trim).collect();
            // Type, length and name; a message with no columns may stop there.
            if p.len() < 3 {
                bad += 1;
                continue;
            }
            let (Ok(id), Ok(len)) = (p[0].parse::<u8>(), p[1].parse::<usize>()) else {
                bad += 1;
                continue;
            };
            let cols = p.get(4..).map(|c| c.join(",")).unwrap_or_default();
            let Some(f) = Fmt::new(id, len, p[2], p.get(3).copied().unwrap_or(""), &cols) else {
                bad += 1;
                continue;
            };
            // FMT's own layout is fixed in DataFlash: a log that never defines it still has
            // its FMT lines as rows of the FMT table, as in a binary log.
            if f.name != "FMT" && !tables.contains_key("FMT") {
                define(&mut tables, &mut order, crate::fmt_fmt());
            }
            // As in binary logs, the first definition stands: a repeated FMT (logs are
            // sometimes concatenated) must not drop the rows read so far. Either way the
            // line is a row of the FMT table, as each FMT record is in a binary log.
            define(&mut tables, &mut order, Some(f));
        }
        let Some(tb) = tables.get_mut(name) else {
            bad += 1;
            continue;
        };
        let nf = tb.fmt.format.len();
        // As many fields as the format has (the last taking the rest of the line); a
        // definition of a message with no columns may end at its name, without the empty
        // Format and Columns.
        let fields = if nf == 0 { 0 } else { rest.splitn(nf, ',').count() };
        let short_fmt = name == "FMT" && fields < nf;
        if (fields != nf && !short_fmt) || (nf == 0 && !rest.trim().is_empty()) {
            bad += 1;
            continue;
        }
        tb.offs.push_ascending(start);
        match tb.fmt.time_field {
            Some((i, scale)) => {
                // Unparseable: NaN, as the column has it (sorted last, at no time), not 0.
                let t = nth_field(rest, nf, i).parse::<f64>().unwrap_or(f64::NAN) * scale;
                if t.is_finite() && t > 0.0 {
                    last_time = t;
                }
                tb.time.push(t);
            }
            None => tb.time.push(last_time),
        }
        let v = |k: usize| nth_field(rest, nf, k);
        match name {
            "UNIT" if nf >= 3 => {
                if let Some(c) = id_char(v(1)) {
                    meta.units.insert(c, unesc(v(2)));
                }
            }
            "MULT" if nf >= 3 => {
                if let (Some(c), Ok(m)) = (id_char(v(1)), v(2).parse()) {
                    meta.mults.insert(c, m);
                }
            }
            "FMTU" if nf >= 4 => {
                if let Ok(t) = v(1).parse::<u8>() {
                    meta.fmtu.insert(t, (unesc(v(2)), unesc(v(3))));
                }
            }
            _ => {}
        }
    }

    if tables.values().all(|t| t.time.is_empty()) {
        return Err(Error::Format("no text DataFlash records found".into()));
    }

    let mut log = Log::new(LogFormat::DataFlashText);
    for name in order {
        let tb = tables.remove(&name).unwrap();
        if tb.time.is_empty() {
            continue;
        }
        let (fields, inst) = meta.field_meta(&tb.fmt);
        let rows = tb.offs.len();
        let fmt = Arc::new(tb.fmt);
        let source: Arc<dyn ColumnSource> =
            Arc::new(TextSource { data: data.clone(), fmt: fmt.clone(), offs: tb.offs });
        let columns = fmt
            .format
            .iter()
            .enumerate()
            .map(|(i, &c)| Column::lazy(source.clone(), i, rows, !is_str(c) && c != 'a'))
            .collect();
        let t = MsgTable { name: name.clone(), base: name, instance: None, fields, columns, time: tb.time };
        for t in split_instances(t, inst) {
            log.messages.insert(t.name.clone(), t);
        }
    }
    if bad > 0 {
        log.warnings.push(format!("{bad} unparseable lines"));
    }
    // Derivation sorts the tables first (and `finalize` checks again, for those it adds).
    log.derive_from_dataflash_tables();
    log.finalize();
    Ok(log)
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_text() {
        let s = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
                 FMT, 130, 20, MSG, QZ, TimeUS,Message\n\
                 FMT, 131, 20, ATT, Qff, TimeUS,Roll,Pitch\n\
                 MSG, 1000000, ArduCopter V4.5.0 (abc), extra\n\
                 ATT, 2000000, 1.5, -2.0\n";
        let log = super::parse_text(s.as_bytes()).unwrap();
        assert_eq!(log.messages["ATT"].num("Roll").as_deref().unwrap(), &[1.5]);
        assert_eq!(log.vehicle, logcore::VehicleType::Copter);
        assert_eq!(log.text[0].text, "ArduCopter V4.5.0 (abc), extra");
    }

    /// A value reads as the binary log holds it: `f` as the nearest f32, scaled integers as
    /// their integer times the scale, and one its type can't hold as written.
    #[test]
    fn values_read_as_their_binary_type() {
        let s = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
                 FMT, 131, 30, TST, QfcLdB, TimeUS,F,C,Lat,D,B\n\
                 TST, 1000000, 0.135, 12.34, -35.3632621, 0.135, 300\n";
        let log = super::parse_text(s.as_bytes()).unwrap();
        let t = &log.messages["TST"];
        let v = |f: &str| t.num(f).unwrap()[0];
        assert_eq!(v("F"), f64::from(0.135f32));
        assert_eq!(v("C"), 1234.0 * 0.01);
        assert_eq!(v("Lat"), -353632621.0 * 1e-7);
        assert_eq!(v("D"), 0.135);
        assert_eq!(v("B"), 300.0, "too big for a byte: as written");
    }

    /// Each FMT line is a row of the FMT table, as each FMT record is in a binary log,
    /// repeated definitions included.
    #[test]
    fn formats_are_rows() {
        let s = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
                 FMT, 131, 11, ATT, Qf, TimeUS,Roll\n\
                 ATT, 1000000, 1.5\n\
                 FMT, 131, 11, ATT, Qf, TimeUS,Roll\n";
        let log = super::parse_text(s.as_bytes()).unwrap();
        let t = &log.messages["FMT"];
        assert_eq!(t.str("Name").unwrap(), ["FMT", "ATT", "ATT"]);
        assert_eq!(t.str("Columns").unwrap()[1], "TimeUS,Roll");
    }

    #[test]
    fn repeated_formats_empty_records_and_nuls() {
        let s = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
                 FMT, 131, 11, ATT, Qf, TimeUS,Roll\n\
                 FMT, 132, 3, MRK, , \n\
                 FMT, 133, 20, TXT, QZ, TimeUS,Text\n\
                 ATT, 1000000, 1.5\n\
                 FMT, 131, 11, ATT, Qf, TimeUS,Roll\n\
                 ATT, 2000000, 2.5\n\
                 MRK\n\
                 TXT, 3000000, ab\\x00cd\n";
        let log = super::parse_text(s.as_bytes()).unwrap();
        assert_eq!(log.messages["ATT"].num("Roll").as_deref().unwrap(), &[1.5, 2.5], "rows before a repeated FMT kept");
        assert_eq!(log.messages["MRK"].time.len(), 1, "a record with no columns");
        assert_eq!(log.messages["TXT"].str("Text").unwrap()[0], "ab", "cut at a NUL, as binary logs are");
        assert!(log.warnings.iter().all(|w| !w.contains("unparseable")), "{:?}", log.warnings);
    }

    /// Broken definitions are counted as unparseable lines; a row whose time won't parse
    /// sits at no time (NaN, as its TimeUS column), not at the log's start.
    #[test]
    fn bad_definitions_counted_and_bad_times_are_nan() {
        let s = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
                 FMT, x, 11, BAD, Qf, TimeUS,A\n\
                 FMT, 140, 11, ODD, Q?, TimeUS,A\n\
                 FMT, 131, 11, ATT, Qf, TimeUS,Roll\n\
                 ATT, 1000000, 1.5\n\
                 ATT, garbage, 2.5\n\
                 ATT, 3000000, 3.5\n";
        let log = super::parse_text(s.as_bytes()).unwrap();
        assert!(log.warnings.iter().any(|w| w.contains('2') && w.contains("unparseable")), "{:?}", log.warnings);
        let att = &log.messages["ATT"];
        assert_eq!(&att.time[..2], &[1.0, 3.0]);
        assert!(att.time[2].is_nan() && att.num("TimeUS").as_deref().unwrap()[2].is_nan());
        assert_eq!(att.num("Roll").as_deref().unwrap()[2], 2.5);
        assert_eq!(log.t_min, 1.0);
    }

    /// A log that never defines FMT, and a definition that ends at its name: both read
    /// with no unparseable lines, each FMT line a row of the FMT table.
    #[test]
    fn fmt_undefined_and_short_definitions() {
        let s = "FMT, 131, 11, ATT, Qf, TimeUS,Roll\n\
                 FMT, 132, 3, MRK\n\
                 FMT, 133, 3, END, \n\
                 ATT, 1000000, 1.5\n\
                 MRK\n\
                 END\n";
        let log = super::parse_text(s.as_bytes()).unwrap();
        assert!(log.warnings.iter().all(|w| !w.contains("unparseable")), "{:?}", log.warnings);
        assert_eq!(log.messages["FMT"].str("Name").unwrap(), ["ATT", "MRK", "END"]);
        assert_eq!(log.messages["ATT"].num("Roll").as_deref().unwrap(), &[1.5]);
        assert_eq!(log.messages["MRK"].time.len(), 1);
        assert_eq!(log.messages["END"].time.len(), 1);
    }

    /// Columns decoded together (each line split once) are those decoded one by one:
    /// every kind of field, a last field with commas in it, and rows enough for several
    /// parts on several cores.
    #[test]
    fn columns_decoded_together_match_one_by_one() {
        use std::fmt::Write;
        let mut s = String::from(
            "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
             FMT, 140, 99, MIX, QfNaBZ, TimeUS,V,Name,Arr,Flag,Msg\n",
        );
        let n = 2 * crate::PAR_COLUMNS_ROWS + 13;
        for r in 0..n {
            writeln!(
                s,
                "MIX, {}, {}, n{}, [{} {} -3], {}, text, with, commas {r}",
                r * 10,
                r as f64 / 8.0,
                r % 7,
                r % 100,
                r % 3,
                r % 256
            )
            .unwrap();
        }
        let together = super::parse_text(s.as_bytes()).unwrap();
        let alone = super::parse_text(s.as_bytes()).unwrap();
        let (t, u) = (&together.messages["MIX"], &alone.messages["MIX"]);
        assert_eq!(t.len(), n);
        let all: Vec<usize> = (0..t.columns.len()).collect();
        t.decode_columns(&all);
        assert!(t.columns.iter().all(|c| c.is_decoded()), "every column at once");
        for (i, (a, b)) in t.columns.iter().zip(&u.columns).enumerate() {
            assert_eq!(format!("{a:?}"), format!("{b:?}"), "column {i}");
        }
        assert_eq!(t.str("Msg").unwrap()[0], "text, with, commas 0");
        assert_eq!(t.str("Name").unwrap()[9], "n2");
        // Some decoded already, one asked twice: the rest decoded, the same values.
        let again = super::parse_text(s.as_bytes()).unwrap();
        let w = &again.messages["MIX"];
        let _ = w.num("V");
        w.decode_columns(&[3, 1, 3, 5]);
        assert!([1, 3, 5].iter().all(|&i| w.columns[i].is_decoded()) && !w.columns[2].is_decoded());
        assert_eq!(format!("{:?}", w.columns[3]), format!("{:?}", u.columns[3]));
    }

    /// A table split by instance, each large enough for its columns to be decoded on every
    /// core: columns stay undecoded until read, and each reads its own instance's rows.
    #[test]
    fn instances_decoded_in_parallel_when_read() {
        use std::fmt::Write;
        let mut s = String::from(
            "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
             FMT, 177, 44, FMTU, QBNN, TimeUS,FmtType,UnitIds,MultIds\n\
             FMT, 131, 15, IMU, QBff, TimeUS,I,GyrX,GyrY\n\
             FMTU, 0, 131, s#--, F---\n",
        );
        let n = crate::PAR_COLUMNS_ROWS + 10;
        for r in 0..2 * n {
            writeln!(s, "IMU, {}, {}, {}, {}", r * 1000, r % 2, r, -(r as f64) / 4.0).unwrap();
        }
        let log = super::parse_text(s.as_bytes()).unwrap();
        let t = log.table("IMU[1]").expect("split by instance");
        assert_eq!(t.time.len(), n);
        let decoded = |t: &logcore::MsgTable| t.columns.iter().map(|c| c.is_decoded()).collect::<Vec<_>>();
        assert_eq!(decoded(t)[2..], [false, false], "not read yet");
        let gx = t.num("GyrX").unwrap();
        assert!(gx.iter().enumerate().all(|(i, &v)| v == (2 * i + 1) as f64));
        assert!(!t.columns[3].is_decoded(), "only the column read");
        let gy = t.num("GyrY").unwrap();
        assert!(gy.iter().enumerate().all(|(i, &v)| v == -((2 * i + 1) as f64) / 4.0));
        let t0 = log.table("IMU[0]").unwrap();
        assert_eq!(decoded(t0)[2..], [false, false], "the other instance's untouched");
        assert!(t0.num("GyrX").unwrap().iter().enumerate().all(|(i, &v)| v == (2 * i) as f64));
    }

    #[test]
    fn derives_from_time_order_not_file_order() {
        // A clock step leaves the later value earlier in the file: the parameter's final value
        // and its history must follow time, not file position.
        let s = "FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns\n\
                 FMT, 130, 31, PARM, QNf, TimeUS,Name,Value\n\
                 PARM, 3000000, ATC_RAT_RLL_P, 0.2\n\
                 PARM, 1000000, ATC_RAT_RLL_P, 0.1\n";
        let log = super::parse_text(s.as_bytes()).unwrap();
        let p = &log.params["ATC_RAT_RLL_P"];
        assert!((p.value - 0.2).abs() < 1e-6, "final value {}", p.value);
        assert_eq!(p.history.len(), 2);
        assert!(p.history[0].0 < p.history[1].0);
        assert_eq!(log.warnings.iter().filter(|w| w.contains("out-of-order")).count(), 1);
    }
}
