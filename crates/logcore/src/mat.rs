//! MATLAB MAT-files (Level 5, uncompressed): double matrices, character arrays and cell
//! arrays, as MATLAB, Octave and SciPy load them.
//!
//! A large matrix is written in two steps, so that its values never have to be held at
//! once: [`matrix_head`] gives what comes before them, then the caller writes its
//! `rows × cols` values, column after column, as little-endian `f64`s. Small values (text,
//! cells, parameters) are built whole as a [`Value`] and written with [`write_value`].
//!
//! A variable is at most 4 GiB: the format stores each one's size in 32 bits.

use std::io::{self, Write};

const MI_INT8: u32 = 1;
const MI_UINT16: u32 = 4;
const MI_INT32: u32 = 5;
const MI_UINT32: u32 = 6;
const MI_DOUBLE: u32 = 9;
const MI_MATRIX: u32 = 14;

const MX_CELL_CLASS: u32 = 1;
const MX_CHAR_CLASS: u32 = 4;
const MX_DOUBLE_CLASS: u32 = 6;

/// The file header: 116 bytes of text, then the version and the byte order.
pub fn header(text: &str) -> [u8; 128] {
    let mut h = [b' '; 128];
    let t = text.as_bytes();
    let n = t.len().min(116);
    h[..n].copy_from_slice(&t[..n]);
    // (no subsystem data)
    h[116..124].fill(0);
    h[124..126].copy_from_slice(&0x0100u16.to_le_bytes());
    h[126..128].copy_from_slice(b"IM");
    h
}

/// A value held whole: a scalar or matrix of doubles, text, or a cell array.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `rows × cols` values, column after column.
    Double { rows: usize, cols: usize, values: Vec<f64> },
    /// A row of text.
    Char(String),
    /// `rows × cols` values, column after column.
    Cell { rows: usize, cols: usize, items: Vec<Value> },
}

impl Value {
    pub fn scalar(v: f64) -> Value {
        Value::Double { rows: 1, cols: 1, values: vec![v] }
    }

    /// A column of values: `n × 1`.
    pub fn column(items: Vec<Value>) -> Value {
        Value::Cell { rows: items.len(), cols: 1, items }
    }
}

fn pad8(n: u64) -> u64 {
    n.div_ceil(8) * 8
}

/// Bytes a matrix's contents take after its tag, but for its data element.
fn matrix_body_head(name: &str) -> u64 {
    // flags, dimensions (two), name
    16 + 16 + 8 + pad8(name.len() as u64)
}

/// The size of a `rows × cols` double matrix named `name`, its tag included.
pub fn matrix_len(name: &str, rows: usize, cols: usize) -> u64 {
    (8 + matrix_body_head(name) + 8).saturating_add(data_len(rows, cols))
}

/// The bytes of a `rows × cols` double matrix's values (saturating: one that large is
/// refused as over 4 GiB).
fn data_len(rows: usize, cols: usize) -> u64 {
    (rows as u64).saturating_mul(cols as u64).saturating_mul(8)
}

/// The size of `value` named `name`, its tag included.
pub fn value_len(name: &str, value: &Value) -> u64 {
    8 + matrix_body_head(name)
        + match value {
            Value::Double { values, .. } => 8 + values.len() as u64 * 8,
            Value::Char(s) => 8 + pad8(s.encode_utf16().count() as u64 * 2),
            Value::Cell { items, .. } => items.iter().map(|v| value_len("", v)).sum(),
        }
}

fn too_large(name: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{name} is over 4 GiB, more than a MAT-file can hold"))
}

fn tag(out: &mut impl Write, ty: u32, len: u64) -> io::Result<()> {
    out.write_all(&ty.to_le_bytes())?;
    out.write_all(&(len as u32).to_le_bytes())
}

fn zeros(out: &mut impl Write, n: u64) -> io::Result<()> {
    out.write_all(&[0u8; 8][..n as usize])
}

/// A matrix's tag, flags, dimensions and name.
fn matrix_start(out: &mut impl Write, name: &str, class: u32, rows: usize, cols: usize, len: u64) -> io::Result<()> {
    let body = len - 8;
    if body > u32::MAX as u64 {
        return Err(too_large(name));
    }
    let dim = |n: usize| i32::try_from(n).map_err(|_| too_large(name));
    tag(out, MI_MATRIX, body)?;
    tag(out, MI_UINT32, 8)?;
    out.write_all(&class.to_le_bytes())?;
    out.write_all(&0u32.to_le_bytes())?;
    tag(out, MI_INT32, 8)?;
    out.write_all(&dim(rows)?.to_le_bytes())?;
    out.write_all(&dim(cols)?.to_le_bytes())?;
    tag(out, MI_INT8, name.len() as u64)?;
    out.write_all(name.as_bytes())?;
    zeros(out, pad8(name.len() as u64) - name.len() as u64)
}

/// What comes before a `rows × cols` double matrix's values (see the module's notes):
/// [`matrix_len`] bytes in all, with the values. Fails for one over 4 GiB.
pub fn matrix_head(out: &mut impl Write, name: &str, rows: usize, cols: usize) -> io::Result<()> {
    let len = matrix_len(name, rows, cols);
    matrix_start(out, name, MX_DOUBLE_CLASS, rows, cols, len)?;
    tag(out, MI_DOUBLE, data_len(rows, cols))
}

/// Write `value` as the variable `name` (`""` inside a cell). Fails for one over 4 GiB.
pub fn write_value(out: &mut impl Write, name: &str, value: &Value) -> io::Result<()> {
    let len = value_len(name, value);
    match value {
        Value::Double { rows, cols, values } => {
            matrix_start(out, name, MX_DOUBLE_CLASS, *rows, *cols, len)?;
            tag(out, MI_DOUBLE, values.len() as u64 * 8)?;
            for v in values {
                out.write_all(&v.to_le_bytes())?;
            }
            Ok(())
        }
        Value::Char(s) => {
            let units: Vec<u16> = s.encode_utf16().collect();
            matrix_start(out, name, MX_CHAR_CLASS, 1, units.len(), len)?;
            let n = units.len() as u64 * 2;
            tag(out, MI_UINT16, n)?;
            for u in units {
                out.write_all(&u.to_le_bytes())?;
            }
            zeros(out, pad8(n) - n)
        }
        Value::Cell { rows, cols, items } => {
            matrix_start(out, name, MX_CELL_CLASS, *rows, *cols, len)?;
            items.iter().try_for_each(|v| write_value(out, "", v))
        }
    }
}

/// A double matrix whose values come from reading a source row by row (see
/// [`write_matrices`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Matrix {
    pub name: String,
    pub rows: usize,
    pub cols: usize,
}

/// What [`write_matrices`]' source gives each row to: `put(k, value)`, `value(c)` being
/// the row's column `c` in matrix `k`.
pub type Put<'a> = dyn FnMut(usize, &dyn Fn(usize) -> f64) + 'a;

/// An error for the first of `matrices` over 4 GiB, which a MAT-file can't hold.
pub fn check_sizes(matrices: &[Matrix]) -> io::Result<()> {
    match matrices.iter().find(|m| matrix_len(&m.name, m.rows, m.cols) - 8 > u32::MAX as u64) {
        Some(m) => Err(too_large(&m.name)),
        None => Ok(()),
    }
}

/// Write `matrices`, in that order, holding no more than about `budget` bytes of values
/// at once. Each matrix is stored column after column, while a source gives its values
/// row after row: so `pass` is called as many times as needed, each time to read the whole
/// source once and give every row, in order, as `put(k, value)` for a row of matrix `k`,
/// `value(c)` being its column `c`. Each call keeps only some columns.
pub fn write_matrices(
    out: &mut impl Write,
    matrices: &[Matrix],
    budget: usize,
    mut pass: impl FnMut(&mut Put),
) -> io::Result<usize> {
    check_sizes(matrices)?;
    let parts = parts(matrices, budget);
    let mut passes = 0;
    let mut done = 0;
    while done < parts.len() {
        let mut size = 0;
        let mut end = done;
        while end < parts.len() && (end == done || size + parts[end].bytes <= budget) {
            size += parts[end].bytes;
            end += 1;
        }
        let group = &parts[done..end];
        // (a matrix has one part at most in a group: two would have been one)
        let mut slot: Vec<Option<usize>> = vec![None; matrices.len()];
        for (i, p) in group.iter().enumerate() {
            slot[p.k] = Some(i);
        }
        let mut bufs: Vec<Vec<f64>> = group.iter().map(|p| vec![0.0; p.bytes / 8]).collect();
        let mut at = vec![0usize; matrices.len()];
        pass(&mut |k, value| {
            let Some(i) = slot.get(k).copied().flatten() else { return };
            let (p, row) = (&group[i], at[k]);
            let n = matrices[k].rows;
            if row >= n {
                return;
            }
            at[k] += 1;
            for c in p.c0..p.c1 {
                bufs[i][(c - p.c0) * n + row] = value(c);
            }
        });
        passes += 1;
        let mut bytes = Vec::with_capacity(8 << 10);
        for (p, buf) in group.iter().zip(&bufs) {
            if p.c0 == 0 {
                let m = &matrices[p.k];
                matrix_head(out, &m.name, m.rows, m.cols)?;
            }
            for chunk in buf.chunks(1 << 10) {
                bytes.clear();
                bytes.extend(chunk.iter().flat_map(|v| v.to_le_bytes()));
                out.write_all(&bytes)?;
            }
        }
        done = end;
    }
    Ok(passes)
}

/// Columns `c0..c1` of matrix `k`: `bytes` of values.
struct Part {
    k: usize,
    c0: usize,
    c1: usize,
    bytes: usize,
}

/// The matrices cut into parts of as many whole columns as fit in `budget` (one at least).
fn parts(matrices: &[Matrix], budget: usize) -> Vec<Part> {
    let mut out = Vec::new();
    for (k, m) in matrices.iter().enumerate() {
        // (a matrix without columns is still written: its head alone)
        if m.cols == 0 {
            out.push(Part { k, c0: 0, c1: 0, bytes: 0 });
        }
        let per = (budget / (m.rows * 8).max(1)).clamp(1, m.cols.max(1));
        let mut c0 = 0;
        while c0 < m.cols {
            let c1 = (c0 + per).min(m.cols);
            out.push(Part { k, c0, c1, bytes: m.rows * (c1 - c0) * 8 });
            c0 = c1;
        }
    }
    out
}

/// A variable as [`variables`] reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub name: String,
    /// 6: double, 4: text, 1: cell.
    pub class: u32,
    pub rows: usize,
    pub cols: usize,
    /// A double matrix's values, column after column.
    pub values: Vec<f64>,
}

/// The variables of a file written here, for checking one (it reads no other MAT-file).
pub fn variables(f: &[u8]) -> Vec<Read> {
    let u32_at = |o: usize| u32::from_le_bytes(f[o..o + 4].try_into().unwrap());
    let mut out = Vec::new();
    let mut o = 128;
    while o + 48 <= f.len() {
        let size = u32_at(o + 4) as usize;
        let class = u32_at(o + 16);
        let (rows, cols) = (u32_at(o + 32) as usize, u32_at(o + 36) as usize);
        let n = u32_at(o + 44) as usize;
        let name = String::from_utf8_lossy(&f[o + 48..o + 48 + n]).into_owned();
        let data = o + 48 + n.div_ceil(8) * 8;
        let values = match class {
            MX_DOUBLE_CLASS => {
                let len = u32_at(data + 4) as usize;
                f[data + 8..data + 8 + len].chunks(8).map(|c| f64::from_le_bytes(c.try_into().unwrap())).collect()
            }
            _ => Vec::new(),
        };
        out.push(Read { name, class, rows, cols, values });
        o += 8 + size;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_bytes_the_format_defines() {
        let mut out = Vec::new();
        matrix_head(&mut out, "A_0", 2, 1).unwrap();
        out.extend(1.0f64.to_le_bytes());
        out.extend(2.5f64.to_le_bytes());
        assert_eq!(out.len() as u64, matrix_len("A_0", 2, 1));
        let u32s: Vec<u32> = out.chunks(4).take(10).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        // miMATRIX, its size; flags: double; dims 2 × 1; name "A_0" (3 bytes, padded to 8).
        assert_eq!(u32s, [14, out.len() as u32 - 8, 6, 8, 6, 0, 5, 8, 2, 1]);
        assert_eq!(&out[40..48], &[1, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(&out[48..56], b"A_0\0\0\0\0\0");
        assert_eq!(&out[56..64], &[9, 0, 0, 0, 16, 0, 0, 0]);

        // A cell of text and a number: every element padded to 8 bytes.
        let v = Value::column(vec![Value::Char("héllo".into()), Value::scalar(3.0)]);
        let mut out = Vec::new();
        write_value(&mut out, "C", &v).unwrap();
        assert_eq!(out.len() as u64, value_len("C", &v));
        assert_eq!(out.len() % 8, 0);
        assert_eq!(header("MATLAB 5.0 MAT-file")[124..], [0, 1, b'I', b'M']);
    }

    #[test]
    fn matrices_read_in_parts_are_the_same() {
        let ms = [
            Matrix { name: "A".into(), rows: 100, cols: 3 },
            Matrix { name: "B".into(), rows: 7, cols: 2 },
            Matrix { name: "E".into(), rows: 0, cols: 2 },
        ];
        let src = |put: &mut Put| {
            for r in 0..100 {
                put(0, &|c| (r * 10 + c) as f64);
                if r % 10 == 0 && r < 70 {
                    put(1, &|c| -((r + c) as f64));
                }
            }
        };
        let mut whole = Vec::new();
        assert_eq!(write_matrices(&mut whole, &ms, 1 << 20, src).unwrap(), 1);
        let mut parts = Vec::new();
        assert!(write_matrices(&mut parts, &ms, 800, src).unwrap() > 1);
        assert!(whole == parts);
        let len: u64 = ms.iter().map(|m| matrix_len(&m.name, m.rows, m.cols)).sum();
        assert_eq!(whole.len() as u64, len);
        // A's column 1, row 2.
        let at = matrix_len("A", 0, 0) as usize + (100 + 2) * 8;
        assert_eq!(f64::from_le_bytes(whole[at..at + 8].try_into().unwrap()), 21.0);
    }

    #[test]
    fn a_variable_over_4_gib_is_refused() {
        let mut out = Vec::new();
        let e = matrix_head(&mut out, "IMU_0", 1 << 26, 9).unwrap_err();
        assert!(e.to_string().contains("IMU_0"), "{e}");
        // (no overflow on the way)
        assert!(matrix_head(&mut out, "X", usize::MAX, usize::MAX).is_err());
    }

    /// A matrix without columns is written, its head alone, without a pass of its own.
    #[test]
    fn a_matrix_without_columns_is_written() {
        let ms = [Matrix { name: "A".into(), rows: 3, cols: 1 }, Matrix { name: "Z".into(), rows: 3, cols: 0 }];
        let mut out = header("test").to_vec();
        let passes = write_matrices(&mut out, &ms, 1 << 20, |put| (0..3).for_each(|r| put(0, &|_| r as f64))).unwrap();
        assert_eq!(passes, 1);
        assert_eq!(out.len() as u64, 128 + matrix_len("A", 3, 1) + matrix_len("Z", 3, 0));
        assert_eq!(variables(&out).iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["A", "Z"]);
    }
}
