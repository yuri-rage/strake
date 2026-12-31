//! A binary log as a MATLAB MAT-file, in the layout Mission Planner writes
//! (`ExtLibs/Utilities/MatLab.cs`), so scripts written for its files read these:
//!
//! - `NAME`: one double matrix per message, a row per record: the record's line number in
//!   the log (every record counts, from 1), then each field in the format's order. A
//!   message with an instance field (`#` in its FMTU units) has one matrix per instance,
//!   `NAME_0`, `NAME_1`, … Text fields are 0, unless their text is a number; arrays are 0.
//! - `NAME_label`: the matrix's column names, `LineNo` first, for every format (but PARM).
//! - `MSG1`, `ISBD1`: each MSG and ISBD record as a cell of its message name and fields.
//! - `PARM`: each parameter's name and last value, sorted by name.
//! - `Seen`: the messages the log holds.
//!
//! Values are as logged (Mission Planner reads them from text, so its last decimals can
//! differ). Rows Mission Planner drops because their text holds a comma or a colon are kept.
//!
//! The matrices are written column after column, as the format stores them, without the
//! log in memory: the file is read again for each part of them that fits in a memory budget.

use crate::{decode_num, decode_str, scan_with, Fmt, FMT_ID};
use logcore::mat::{self, Value};
use std::collections::HashMap;
use std::io::{self, Write};

/// What an export wrote.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MatReport {
    /// Records read, of every type.
    pub records: usize,
    /// Variables written.
    pub variables: usize,
    /// Records left out: of a format whose field names don't match its fields.
    pub skipped: usize,
}

/// Memory for one part of the matrices.
const BUDGET: usize = 512 << 20;

/// Write the log `data` as a MAT-file to `out`. Fails for a matrix over 4 GiB, which the
/// format can't hold, before anything is written.
pub fn bin_to_mat_to(data: &[u8], out: &mut impl Write) -> io::Result<MatReport> {
    bin_to_mat_with(data, out, BUDGET)
}

/// A field's value in a matrix: scaled types as their decimal value, text as its number
/// (0 if it isn't one), arrays 0.
fn field_value(c: char, b: &[u8], o: usize) -> f64 {
    let i16_at = || i16::from_le_bytes([b[o], b[o + 1]]) as f64;
    let u16_at = || u16::from_le_bytes([b[o], b[o + 1]]) as f64;
    let i32_at = || i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as f64;
    let u32_at = || u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as f64;
    match c {
        'c' => i16_at() / 100.0,
        'C' => u16_at() / 100.0,
        'e' => i32_at() / 100.0,
        'E' => u32_at() / 100.0,
        'L' => i32_at() / 1e7,
        'n' | 'N' | 'Z' => {
            let n = crate::type_size(c).unwrap_or(0);
            decode_str(&b[o..o + n]).trim().parse().unwrap_or(0.0)
        }
        'a' => 0.0,
        _ => decode_num(c, b, o),
    }
}

/// A field's text, as Mission Planner's text logs give it.
fn field_text(c: char, b: &[u8], o: usize) -> String {
    match c {
        'n' | 'N' | 'Z' => decode_str(&b[o..o + crate::type_size(c).unwrap_or(0)]),
        _ => {
            let v = field_value(c, b, o);
            if v.fract() == 0.0 && v.abs() < 1e15 {
                format!("{}", v as i64)
            } else {
                format!("{v}")
            }
        }
    }
}

/// One item of a MSG or ISBD cell: a number, a list (`[1 2 3]`) as a cell, or text.
fn text_item(s: &str) -> Value {
    let s = s.trim();
    // (only a number: "inf" and "nan" are words in a message, kept as text)
    if let Some(v) = s.parse::<f64>().ok().filter(|v| v.is_finite()) {
        return Value::scalar(v);
    }
    if s.starts_with('[') && s.ends_with(']') {
        return Value::column(s.split([' ', '[', ']']).filter(|p| !p.is_empty()).map(text_item).collect());
    }
    Value::Char(s.to_string())
}

/// The matrices: one per message, or per instance of it.
#[derive(Default)]
struct Matrices {
    names: Vec<String>,
    /// 1 + fields.
    cols: Vec<usize>,
    by_name: HashMap<String, usize>,
    /// Per format id, each instance field value's bytes (empty without one) and its matrix.
    found: Vec<Vec<(Vec<u8>, usize)>>,
}

impl Matrices {
    /// The matrix of a record of `fmt` (whose instance field is `inst`).
    fn of(&mut self, fmt: &Fmt, inst: Option<usize>, body: &[u8]) -> usize {
        if self.found.is_empty() {
            self.found = vec![Vec::new(); 256];
        }
        // (a corrupt FMTU can mark a field the format or record doesn't have: no instance)
        let inst = inst.filter(|&i| {
            i < fmt.format.len().min(fmt.offsets.len())
                && fmt.offsets[i] + crate::type_size(fmt.format[i]).unwrap_or(0) <= body.len()
        });
        let raw = match inst {
            Some(i) => &body[fmt.offsets[i]..fmt.offsets[i] + crate::type_size(fmt.format[i]).unwrap_or(0)],
            None => &[][..],
        };
        let found = &mut self.found[fmt.id as usize];
        if let Some((_, k)) = found.iter().find(|(r, _)| r == raw) {
            return *k;
        }
        let name = match inst {
            Some(i) => format!("{}_{}", fmt.name, field_text(fmt.format[i], body, fmt.offsets[i]).trim()),
            None => fmt.name.clone(),
        };
        let k = *self.by_name.entry(name.clone()).or_insert_with(|| {
            self.names.push(name);
            self.cols.push(1 + fmt.format.len());
            self.names.len() - 1
        });
        found.push((raw.to_vec(), k));
        k
    }
}

/// A record, as the export sees it.
enum Rec<'a> {
    /// A format: its body.
    Fmt(&'a [u8]),
    Parm(&'a Fmt, &'a [u8]),
    /// A row of matrix `k`.
    Row {
        line: usize,
        k: usize,
        fmt: &'a Fmt,
        body: &'a [u8],
    },
    /// Left out (see [`MatReport::skipped`]).
    Skipped,
}

/// Every record of `data`, in order, its matrix found in `m`.
fn walk(data: &[u8], inst: &[Option<usize>; 256], m: &mut Matrices, mut on: impl FnMut(Rec)) {
    let mut line = 0;
    scan_with(data, |pos, id, fmt| {
        line += 1;
        let body = &data[pos + 3..pos + fmt.len];
        let rec = if id == FMT_ID {
            Rec::Fmt(body)
        } else if fmt.name == "PARM" {
            Rec::Parm(fmt, body)
        } else if fmt.format.len() != fmt.columns.len() {
            Rec::Skipped
        } else {
            let k = m.of(fmt, inst[id as usize], body);
            if m.cols[k] == 1 + fmt.format.len() {
                Rec::Row { line, k, fmt, body }
            } else {
                Rec::Skipped
            }
        };
        on(rec);
    });
}

/// [`bin_to_mat_to`] with `budget` bytes for each part of the matrices.
fn bin_to_mat_with(data: &[u8], out: &mut impl Write, budget: usize) -> io::Result<MatReport> {
    // Each format's instance field, from the units of every FMTU in the log.
    let (_, meta, ..) = scan_with(data, |_, _, _| {});
    let mut inst = [None; 256];
    for (&id, (units, _)) in &meta.fmtu {
        inst[id as usize] = units.chars().position(|c| c == '#');
    }

    // Counted: every matrix's rows; and all else, which the file holds whole.
    let mut m = Matrices::default();
    let mut report = MatReport::default();
    let mut rows: Vec<usize> = Vec::new();
    let mut labels: Vec<(String, Vec<String>)> = Vec::new();
    let mut params: std::collections::BTreeMap<String, f64> = Default::default();
    let mut cells: Vec<(String, Vec<Value>)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    walk(data, &inst, &mut m, |rec| {
        report.records += 1;
        match rec {
            Rec::Fmt(body) => {
                let name = decode_str(&body[2..6]);
                if name == "PARM" {
                    return;
                }
                let cols = std::iter::once("LineNo".to_string())
                    .chain(decode_str(&body[22..86]).split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()))
                    .collect();
                match labels.iter_mut().find(|l| l.0 == name) {
                    Some(l) => l.1 = cols,
                    None => labels.push((name, cols)),
                }
            }
            Rec::Parm(fmt, body) => {
                let at = |n: &str| fmt.columns.iter().position(|c| c == n);
                if let (Some(n), Some(v)) = (at("Name"), at("Value")) {
                    let name = field_text(fmt.format[n], body, fmt.offsets[n]);
                    params.insert(name, field_value(fmt.format[v], body, fmt.offsets[v]));
                }
            }
            Rec::Row { k, fmt, body, .. } => {
                if k >= rows.len() {
                    rows.resize(k + 1, 0);
                }
                rows[k] += 1;
                if rows[k] == 1 && !seen.contains(&fmt.name) {
                    seen.push(fmt.name.clone());
                }
                if matches!(fmt.name.as_str(), "MSG" | "ISBD") {
                    let mut items = vec![Value::Char(fmt.name.clone())];
                    for (i, &c) in fmt.format.iter().enumerate() {
                        items.push(match c {
                            'n' | 'N' | 'Z' => text_item(&field_text(c, body, fmt.offsets[i])),
                            _ => Value::scalar(field_value(c, body, fmt.offsets[i])),
                        });
                    }
                    let name = format!("{}1", fmt.name);
                    match cells.iter_mut().find(|c| c.0 == name) {
                        Some(c) => c.1.push(Value::column(items)),
                        None => cells.push((name, vec![Value::column(items)])),
                    }
                }
            }
            Rec::Skipped => report.skipped += 1,
        }
    });
    rows.resize(m.names.len(), 0);

    // Everything but the matrices' values, refused before anything is written if too large.
    let labels: Vec<(String, Value)> = labels
        .into_iter()
        .map(|(n, cols)| (format!("{n}_label"), Value::column(cols.into_iter().map(Value::Char).collect())))
        .collect();
    let mut tail: Vec<(String, Value)> =
        cells.into_iter().map(|(n, items)| (n, Value::Cell { rows: 1, cols: items.len(), items })).collect();
    let (names, values): (Vec<Value>, Vec<Value>) =
        params.into_iter().map(|(n, v)| (Value::Char(n), Value::scalar(v))).unzip();
    let n = names.len();
    tail.push(("PARM".into(), Value::Cell { rows: n, cols: 2, items: names.into_iter().chain(values).collect() }));
    tail.push(("Seen".into(), Value::column(seen.into_iter().map(Value::Char).collect())));
    let matrices: Vec<mat::Matrix> = (m.names.iter().zip(&rows).zip(&m.cols))
        .map(|((name, &rows), &cols)| mat::Matrix { name: name.clone(), rows, cols })
        .collect();
    mat::check_sizes(&matrices).map_err(|e| io::Error::new(e.kind(), format!("{e}: export a slice of the log")))?;
    for (name, v) in labels.iter().chain(&tail) {
        if mat::value_len(name, v) - 8 > u32::MAX as u64 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{name} is over 4 GiB")));
        }
    }

    out.write_all(&mat::header("MATLAB 5.0 MAT-file, written by Strake from an ArduPilot log"))?;
    for (name, v) in &labels {
        mat::write_value(out, name, v)?;
    }

    // The matrices, in parts of whole columns, each read in one pass over the file.
    mat::write_matrices(out, &matrices, budget, |put| {
        walk(data, &inst, &mut m, |rec| {
            if let Rec::Row { line, k, fmt, body } = rec {
                put(k, &|c| {
                    if c == 0 {
                        line as f64
                    } else {
                        field_value(fmt.format[c - 1], body, fmt.offsets[c - 1])
                    }
                });
            }
        })
    })?;
    for (name, v) in &tail {
        mat::write_value(out, name, v)?;
    }
    report.variables = labels.len() + matrices.len() + tail.len();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(name: &str) -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs").join(name)).unwrap()
    }

    #[test]
    fn writes_mission_planners_layout() {
        let data = log("copter.bin");
        let mut whole = Vec::new();
        let r = bin_to_mat_to(&data, &mut whole).unwrap();
        // (pymavlink reads 140242 records; ATT's first is the 2045th, MSG's the 7th)
        assert_eq!((r.records, r.skipped), (140242, 0));
        // Read in parts of a few columns, one pass each: the same file.
        let mut parts = Vec::new();
        bin_to_mat_with(&data, &mut parts, 128 << 10).unwrap();
        assert!(parts == whole, "written in parts");

        let vars = mat::variables(&whole);
        assert_eq!(vars.len(), r.variables);
        let get = |n: &str| vars.iter().find(|v| v.name == n).unwrap_or_else(|| panic!("no {n}"));
        let att = get("ATT");
        assert_eq!((att.class, att.rows, att.cols), (6, 988, 9));
        // Column after column: line numbers, then TimeUS.
        assert_eq!(att.values[0], 2045.0);
        assert_eq!(att.values[988], 45641736.0);
        // One matrix per instance, named for it; the labels once, LineNo first.
        assert_eq!(get("IMU_1").values[2470 * 2], 1.0, "IMU_1's I");
        assert!(vars.iter().all(|v| v.name != "IMU" && v.name != "PARM_label"));
        let l = get("GPS_label");
        assert_eq!((l.class, l.rows, l.cols), (1, 16, 1));
        assert_eq!(get("MSG").values[0], 7.0);
        // Cells: each MSG, every parameter (name, value), the messages seen.
        assert_eq!((get("MSG1").rows, get("MSG1").cols), (1, 44));
        assert_eq!((get("PARM").class, get("PARM").rows, get("PARM").cols), (1, 1458, 2));
        assert_eq!((get("Seen").rows, get("Seen").cols), (76, 1));
    }

    #[test]
    fn fields_read_as_mission_planner_reads_them() {
        let mut b = Vec::new();
        b.extend(1234i16.to_le_bytes());
        b.extend((-356_790_400i32).to_le_bytes());
        b.extend(b"12.5\0\0");
        assert_eq!(field_value('c', &b, 0), 12.34);
        assert_eq!(field_value('L', &b, 2), -35.67904);
        assert_eq!(field_text('c', &b, 0), "12.34");
        assert_eq!(field_text('h', &b, 0), "1234");
        assert_eq!(text_item(" PreArm: Compass "), Value::Char("PreArm: Compass".into()));
        assert_eq!(
            text_item("[1 2 x]"),
            Value::column(vec![Value::scalar(1.0), Value::scalar(2.0), Value::Char("x".into())])
        );
        assert_eq!(text_item("4.5"), Value::scalar(4.5));
        assert_eq!(text_item("inf"), Value::Char("inf".into()), "a word, not a number");
        assert_eq!(text_item("NaN"), Value::Char("NaN".into()));
    }

    /// An instance field a corrupt FMTU marks past the format's fields, or past the record,
    /// gives no instance rather than a panic.
    #[test]
    fn an_instance_field_out_of_range() {
        let fmt = Fmt {
            id: 200,
            len: 3 + 4,
            name: "XYZ".into(),
            format: vec!['B', 'B', 'h'],
            columns: vec!["A".into(), "I".into(), "C".into()],
            offsets: vec![0, 1, 2],
            time_field: None,
        };
        let mut m = Matrices::default();
        let body = [1u8, 2, 3, 0];
        let whole = m.of(&fmt, None, &body);
        assert_eq!(m.of(&fmt, Some(7), &body), whole, "past the format");
        assert_eq!(m.of(&fmt, Some(2), &body[..3]), whole, "past the record");
        let one = m.of(&fmt, Some(1), &body);
        assert_eq!(m.names[one], "XYZ_2");
    }
}
