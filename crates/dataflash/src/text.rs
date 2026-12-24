//! Text DataFlash logs ("NAME, v1, v2, ..." per line), as produced by
//! Mission Planner or `mavlogdump.py --format text`-style converters.

use crate::{is_str, split_instances, Error, Fmt, Meta};
use logcore::{Column, Log, LogFormat, MsgTable};
use std::collections::HashMap;

enum Builder {
    Num(Vec<f64>),
    Str(Vec<String>),
    /// 16-bit integers (`a`).
    Arr(Vec<f32>),
}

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

struct TableBuilder {
    fmt: Fmt,
    cols: Vec<Builder>,
    time: Vec<f64>,
}

pub fn parse_text(data: &[u8]) -> Result<Log, Error> {
    let text = String::from_utf8_lossy(data);
    let mut tables: HashMap<String, TableBuilder> = HashMap::new();
    /// A table for `f`, unless its message already has one.
    fn define(tables: &mut HashMap<String, TableBuilder>, order: &mut Vec<String>, f: Option<Fmt>) {
        let Some(f) = f else { return };
        if tables.contains_key(&f.name) {
            return;
        }
        order.push(f.name.clone());
        let cols = f
            .format
            .iter()
            .map(|&c| {
                if is_str(c) {
                    Builder::Str(vec![])
                } else if c == 'a' {
                    Builder::Arr(vec![])
                } else {
                    Builder::Num(vec![])
                }
            })
            .collect();
        tables.insert(f.name.clone(), TableBuilder { fmt: f, cols, time: vec![] });
    }
    let mut order: Vec<String> = Vec::new();
    let mut meta = Meta::default();
    let mut last_time = 0.0;
    let mut bad = 0usize;
    let mut buf = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // A record of a type with no columns is its name alone.
        let (name, rest) = line.split_once(',').unwrap_or((line, ""));
        let name = name.trim();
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
        let mut vals: Vec<&str> = if nf == 0 { vec![] } else { rest.splitn(nf, ',').map(str::trim).collect() };
        if name == "FMT" && vals.len() < nf {
            // A definition of a message with no columns may end at its name, without the
            // empty Format and Columns.
            vals.resize(nf, "");
        }
        if vals.len() != nf || (nf == 0 && !rest.trim().is_empty()) {
            bad += 1;
            continue;
        }
        for ((b, v), &ty) in tb.cols.iter_mut().zip(&vals).zip(&tb.fmt.format) {
            match b {
                Builder::Num(c) => c.push(number(ty, v, &mut buf)),
                Builder::Str(c) => c.push(unesc(v)),
                Builder::Arr(c) => {
                    let inner = v.trim_start_matches('[').trim_end_matches(']');
                    let mut row: Vec<f32> = inner
                        .split([' ', ','])
                        .filter(|x| !x.is_empty())
                        .map(|x| x.parse().unwrap_or(f32::NAN))
                        .collect();
                    row.resize(32, f32::NAN);
                    c.extend(row);
                }
            }
        }
        match tb.fmt.time_field {
            Some((i, scale)) => {
                // Unparseable: NaN, as the column has it (sorted last, at no time), not 0.
                let t = vals[i].parse::<f64>().unwrap_or(f64::NAN) * scale;
                if t.is_finite() && t > 0.0 {
                    last_time = t;
                }
                tb.time.push(t);
            }
            None => tb.time.push(last_time),
        }
        match name {
            "UNIT" if nf >= 3 => {
                if let Some(c) = id_char(vals[1]) {
                    meta.units.insert(c, unesc(vals[2]));
                }
            }
            "MULT" if nf >= 3 => {
                if let (Some(c), Ok(m)) = (id_char(vals[1]), vals[2].parse()) {
                    meta.mults.insert(c, m);
                }
            }
            "FMTU" if nf >= 4 => {
                if let Ok(t) = vals[1].parse::<u8>() {
                    meta.fmtu.insert(t, (unesc(vals[2]), unesc(vals[3])));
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
        let columns = tb
            .cols
            .into_iter()
            .map(|b| match b {
                Builder::Num(v) => Column::Num(v),
                Builder::Str(v) => Column::Str(v),
                Builder::Arr(v) => Column::Array { data: v, width: 32 },
            })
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
