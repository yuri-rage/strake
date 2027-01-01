//! Unified, columnar data model shared by all log parsers and the GUI.

pub mod batch;
pub mod enums;
pub mod mat;
pub mod mission;
pub mod offsets;
pub mod vehicle;

pub use batch::FilterStage;
pub use enums::{parse_enum_value, EnumTable, EnumValue, FieldEnums};
use indexmap::IndexMap;
pub use mission::{Mission, MissionRow, PlanKind, Plans};
use std::borrow::Cow;
use std::collections::HashMap;
pub use vehicle::VehicleType;

/// One column of a message table.
#[derive(Clone)]
pub enum Column {
    /// Numeric values, as f64.
    Num(Vec<f64>),
    /// Numeric values every one of which an f32 holds exactly (logged floats, and integers
    /// of 16 bits or fewer): half the memory of [`Column::Num`], for the same values.
    /// [`Column::as_num`] widens them.
    F32(Vec<f32>),
    /// Fixed-length char fields (n/N/Z).
    Str(Vec<String>),
    /// Fixed-size arrays (format char `a`: 16-bit integers; long MAVLink arrays), flattened
    /// with `width` elements per row: f32, which holds every such value exactly.
    Array { data: Vec<f32>, width: usize },
    /// A column decoded from its source the first time it is read (a log's file, for
    /// DataFlash): every accessor reads the decoded column, which is never itself `Lazy`.
    /// A `match` on the variants takes [`Column::resolved`] first.
    Lazy(std::sync::Arc<LazyColumn>),
}

/// Prints the column's values, decoding a [`Column::Lazy`] one: two logs that hold the same
/// values print the same, however they hold them.
impl std::fmt::Debug for Column {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Column::Num(v) => f.debug_tuple("Num").field(v).finish(),
            Column::F32(v) => f.debug_tuple("F32").field(v).finish(),
            Column::Str(v) => f.debug_tuple("Str").field(v).finish(),
            Column::Array { data, width } => f.debug_struct("Array").field("data", data).field("width", width).finish(),
            Column::Lazy(l) => l.get().fmt(f),
        }
    }
}

/// A log file's bytes (read into memory, or memory-mapped), shared by every table whose
/// columns are decoded from them.
pub type Bytes = std::sync::Arc<dyn AsRef<[u8]> + Send + Sync>;

/// Where a table's lazy columns come from: decodes one of them, and makes a source with the
/// table's rows reordered.
pub trait ColumnSource: Send + Sync {
    /// Field `field`'s values, every row. Never a [`Column::Lazy`].
    fn decode(&self, field: usize) -> Column;
    /// Fields `fields`' values (no field twice), in that order, as [`decode`](Self::decode)
    /// gives them. A source whose fields are read together (a text log's lines, split once
    /// for all of them) reads them in one pass.
    fn decode_fields(&self, fields: &[usize]) -> Vec<Column> {
        fields.iter().map(|&f| self.decode(f)).collect()
    }
    /// The same columns with the rows at `idx`, in that order (each index below the number
    /// of rows).
    fn take(&self, idx: &[usize]) -> std::sync::Arc<dyn ColumnSource>;
    /// A field's bytes as the log holds them, every row, whole (trailing zeros and all): for
    /// a string field that holds data, not text (a DataFlash `FILE` record's `Data`), which
    /// [`decode`](Self::decode) would cut at the first zero, or a 64-bit integer that an f64
    /// would round (a DroneCAN node's unique ID). `None` for a source that keeps only text.
    fn bytes(&self, _field: usize) -> Option<Vec<Vec<u8>>> {
        None
    }
}

/// A [`Column::Lazy`]: one field of a [`ColumnSource`], decoded on first use.
pub struct LazyColumn {
    source: std::sync::Arc<dyn ColumnSource>,
    field: usize,
    rows: usize,
    /// Whether the field is numeric, known before decoding.
    numeric: bool,
    decoded: std::sync::OnceLock<Column>,
}

impl LazyColumn {
    /// Field `field` of `source`, which has `rows` rows; `numeric` says whether it decodes
    /// to [`Column::Num`] or [`Column::F32`].
    pub fn new(source: std::sync::Arc<dyn ColumnSource>, field: usize, rows: usize, numeric: bool) -> Self {
        LazyColumn { source, field, rows, numeric, decoded: std::sync::OnceLock::new() }
    }

    /// The decoded column, decoding it the first time.
    pub fn get(&self) -> &Column {
        self.decoded.get_or_init(|| self.source.decode(self.field))
    }

    /// Whether it has been decoded yet.
    pub fn is_decoded(&self) -> bool {
        self.decoded.get().is_some()
    }
}

impl Column {
    /// A lazy column: see [`LazyColumn::new`].
    pub fn lazy(source: std::sync::Arc<dyn ColumnSource>, field: usize, rows: usize, numeric: bool) -> Column {
        Column::Lazy(std::sync::Arc::new(LazyColumn::new(source, field, rows, numeric)))
    }

    /// The column as values: a [`Column::Lazy`] decoded (the first time), any other itself.
    pub fn resolved(&self) -> &Column {
        match self {
            Column::Lazy(l) => l.get(),
            c => c,
        }
    }

    /// Make the column `n` rows long, padding with NaN or empty strings, or cutting rows (a
    /// lazy column of another length is decoded to do so).
    pub fn fix_length(&mut self, n: usize) {
        match self {
            Column::Num(v) => v.resize(n, f64::NAN),
            Column::F32(v) => v.resize(n, f32::NAN),
            Column::Str(v) => v.resize(n, String::new()),
            Column::Array { data, width } => data.resize(n * *width, f32::NAN),
            Column::Lazy(l) if l.rows == n => {}
            Column::Lazy(l) => {
                let mut d = l.get().clone();
                d.fix_length(n);
                *self = d;
            }
        }
    }

    /// Whether reading this column's values needs no decoding (it is not lazy, or has been
    /// decoded).
    pub fn is_decoded(&self) -> bool {
        match self {
            Column::Lazy(l) => l.is_decoded(),
            _ => true,
        }
    }

    /// The rows at `idx`, in that order. A row past the column's end (malformed input)
    /// is NaN, or empty.
    pub fn take(&self, idx: &[usize]) -> Column {
        match self {
            Column::Lazy(l) if !l.is_decoded() && idx.iter().all(|&i| i < l.rows) => {
                Column::lazy(l.source.take(idx), l.field, idx.len(), l.numeric)
            }
            Column::Lazy(l) => l.get().take(idx),
            Column::Num(v) => Column::Num(idx.iter().map(|&i| v.get(i).copied().unwrap_or(f64::NAN)).collect()),
            Column::F32(v) => Column::F32(idx.iter().map(|&i| v.get(i).copied().unwrap_or(f32::NAN)).collect()),
            Column::Str(v) => Column::Str(idx.iter().map(|&i| v.get(i).cloned().unwrap_or_default()).collect()),
            Column::Array { data, width } => {
                let w = *width;
                // Into one buffer: a temporary per row cost an allocation per row (ISBD
                // tables have hundreds of thousands).
                let mut out = Vec::with_capacity(idx.len() * w);
                for &i in idx {
                    match data.get(i * w..(i + 1) * w) {
                        Some(row) => out.extend_from_slice(row),
                        None => out.resize(out.len() + w, f32::NAN),
                    }
                }
                Column::Array { data: out, width: w }
            }
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Column::Num(v) => v.len(),
            Column::F32(v) => v.len(),
            Column::Str(v) => v.len(),
            Column::Array { data, width } => data.len() / (*width).max(1),
            Column::Lazy(l) => l.rows,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The values as f64: borrowed from a [`Column::Num`], widened from a [`Column::F32`].
    pub fn as_num(&self) -> Option<Cow<'_, [f64]>> {
        match self {
            Column::Num(v) => Some(Cow::Borrowed(v)),
            Column::F32(v) => Some(Cow::Owned(v.iter().map(|&x| x as f64).collect())),
            Column::Lazy(l) => l.get().as_num(),
            _ => None,
        }
    }
    /// Whether this is a numeric column (without widening it, or decoding it).
    pub fn is_num(&self) -> bool {
        match self {
            Column::Lazy(l) => l.numeric,
            c => matches!(c, Column::Num(_) | Column::F32(_)),
        }
    }
    /// Value of row `i` of a numeric column (without widening the column).
    pub fn num_at(&self, i: usize) -> Option<f64> {
        match self {
            Column::Num(v) => v.get(i).copied(),
            Column::F32(v) => v.get(i).map(|&x| x as f64),
            Column::Lazy(l) => l.get().num_at(i),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&[String]> {
        match self {
            Column::Str(v) => Some(v),
            Column::Lazy(l) => l.get().as_str(),
            _ => None,
        }
    }
    /// Value of row `i` formatted for display.
    pub fn display(&self, i: usize) -> String {
        match self {
            Column::Num(v) => v.get(i).map_or_else(String::new, |x| fmt_num(*x)),
            Column::F32(v) => v.get(i).map_or_else(String::new, |&x| fmt_num(x as f64)),
            Column::Str(v) => v.get(i).cloned().unwrap_or_default(),
            Column::Array { data, width } => {
                let row = data.get(i * width..(i + 1) * width).unwrap_or_default();
                format!("[{}]", row.iter().map(|&x| fmt_num(x as f64)).collect::<Vec<_>>().join(", "))
            }
            Column::Lazy(l) => l.get().display(i),
        }
    }
}

/// The order times are sorted in: by value, `-0.0` equal to `0.0`, and any NaN (of either
/// sign: `total_cmp` alone would put `-NaN` first) after every number.
pub fn time_cmp(a: f64, b: f64) -> std::cmp::Ordering {
    let key = |x: f64| if x.is_nan() { f64::NAN } else { x + 0.0 }; // `+ 0.0`: -0.0 → 0.0
    key(a).total_cmp(&key(b))
}

/// `x <= t` in [`time_cmp`] order, so a binary search over sorted times stays valid with
/// NaNs among them.
pub fn at_or_before(x: f64, t: f64) -> bool {
    time_cmp(x, t).is_le()
}

/// Compact display of a value: integers without decimals, others with up to
/// 6 decimals, very small or large magnitudes in scientific notation.
pub fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else if v.is_finite() && (v.abs() < 1e-4 || v.abs() >= 1e15) {
        format!("{v:.4e}")
    } else {
        let s = format!("{:.6}", v);
        let s = s.trim_end_matches('0');
        s.trim_end_matches('.').to_string()
    }
}

/// `v` to `digits` significant digits, for readouts: small signals (gyro bias, EKF
/// variances) keep their digits instead of rounding to 0, and trailing zeros are dropped.
/// Very large or small magnitudes use scientific notation.
pub fn fmt_sig(v: f64, digits: usize) -> String {
    if !v.is_finite() {
        return fmt_num(v);
    }
    if v == 0.0 {
        return "0".into();
    }
    let digits = digits.max(1);
    let mag = v.abs().log10().floor() as i32;
    if !(-4..9).contains(&mag) {
        return format!("{v:.*e}", digits - 1);
    }
    let decimals = (digits as i32 - 1 - mag).max(0) as usize;
    let s = format!("{v:.decimals$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    if s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

#[derive(Debug, Clone, Default)]
pub struct FieldMeta {
    pub name: String,
    /// Unit label, e.g. "deg", "m/s".
    pub unit: Option<String>,
    /// Multiplier from FMTU (informational; values are stored as logged, after format scaling).
    pub mult: Option<f64>,
    /// Original DataFlash format char, or a synthetic one for other sources.
    pub kind: char,
}

/// Rows `idx` of each column, as [`Column::take`] takes them, except that undecoded lazy
/// columns sharing a source (a table's fields) share one copy of its rows, made once,
/// rather than one copy per column.
pub fn take_columns(columns: &[Column], idx: &[usize]) -> Vec<Column> {
    type Taken = (*const (), std::sync::Arc<dyn ColumnSource>);
    let mut taken: Vec<Taken> = Vec::new();
    columns
        .iter()
        .map(|c| match c {
            Column::Lazy(l) if !l.is_decoded() && idx.iter().all(|&i| i < l.rows) => {
                let key = std::sync::Arc::as_ptr(&l.source) as *const ();
                let source = match taken.iter().find(|(k, _)| *k == key) {
                    Some((_, s)) => s.clone(),
                    None => {
                        let s = l.source.take(idx);
                        taken.push((key, s.clone()));
                        s
                    }
                };
                Column::lazy(source, l.field, idx.len(), l.numeric)
            }
            other => other.take(idx),
        })
        .collect()
}

/// All rows of one message type (or one instance of a multi-instance message).
#[derive(Debug, Clone, Default)]
pub struct MsgTable {
    /// Display name, e.g. `"ATT"` or `"GPS[1]"`.
    pub name: String,
    /// Base message name without instance, e.g. "GPS".
    pub base: String,
    pub instance: Option<i64>,
    pub fields: Vec<FieldMeta>,
    pub columns: Vec<Column>,
    /// Timestamp of every row in seconds since boot.
    pub time: Vec<f64>,
}

impl MsgTable {
    /// Decode the columns at `idx` that are lazy and not yet decoded, those of one source
    /// together ([`ColumnSource::decode_fields`]): for reading many of a table's columns
    /// (an export of all its fields), where one at a time would read its source once each.
    pub fn decode_columns(&self, idx: &[usize]) {
        let mut groups: Vec<Vec<&LazyColumn>> = Vec::new();
        for c in idx.iter().filter_map(|&i| self.columns.get(i)) {
            let Column::Lazy(l) = c else { continue };
            if l.is_decoded() {
                continue;
            }
            let same = |a: &LazyColumn| {
                std::ptr::addr_eq(std::sync::Arc::as_ptr(&a.source), std::sync::Arc::as_ptr(&l.source))
            };
            match groups.iter_mut().find(|g| same(g[0])) {
                // (a field once: another column of it decodes when read)
                Some(g) if !g.iter().any(|x| x.field == l.field) => g.push(l),
                Some(_) => {}
                None => groups.push(vec![l]),
            }
        }
        for g in groups {
            let fields: Vec<usize> = g.iter().map(|l| l.field).collect();
            for (l, c) in g.iter().zip(g[0].source.decode_fields(&fields)) {
                // (decoded meanwhile on another thread: the same values)
                let _ = l.decoded.set(c);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.time.len()
    }
    pub fn is_empty(&self) -> bool {
        self.time.is_empty()
    }
    pub fn field_index(&self, name: &str) -> Option<usize> {
        self.fields
            .iter()
            .position(|f| f.name == name)
            .or_else(|| self.fields.iter().position(|f| f.name.eq_ignore_ascii_case(name)))
    }
    /// A numeric field's values ([`Column::as_num`]: a copy for an f32 column).
    pub fn num(&self, name: &str) -> Option<Cow<'_, [f64]>> {
        self.field_index(name).and_then(|i| self.columns.get(i)?.as_num())
    }
    /// Whether the table has a numeric field `name` (without copying it).
    pub fn has_num(&self, name: &str) -> bool {
        self.field_index(name).and_then(|i| self.columns.get(i)).is_some_and(Column::is_num)
    }
    /// Value of row `i` of a numeric field, without copying the column.
    pub fn num_at(&self, name: &str, i: usize) -> Option<f64> {
        self.field_index(name).and_then(|f| self.columns.get(f)?.num_at(i))
    }
    pub fn str(&self, name: &str) -> Option<&[String]> {
        self.field_index(name).and_then(|i| self.columns.get(i)?.as_str())
    }
    /// A field's bytes as the log holds them, every row ([`ColumnSource::bytes`]): `None`
    /// when the table's source keeps only text.
    pub fn bytes(&self, name: &str) -> Option<Vec<Vec<u8>>> {
        match self.columns.get(self.field_index(name)?)? {
            Column::Lazy(l) => l.source.bytes(l.field),
            _ => None,
        }
    }
    /// Reorder rows by time (stable) if they are not already sorted, so binary
    /// searches on `time` are valid even with clock steps in the source.
    pub fn sort_by_time(&mut self) {
        if self.is_time_sorted() {
            return;
        }
        let mut idx: Vec<usize> = (0..self.time.len()).collect();
        idx.sort_by(|&a, &b| time_cmp(self.time[a], self.time[b]));
        self.time = idx.iter().map(|&i| self.time[i]).collect();
        self.columns = take_columns(&self.columns, &idx);
    }

    /// Rows `idx` of every column (see [`take_columns`]).
    pub fn take_columns(&self, idx: &[usize]) -> Vec<Column> {
        take_columns(&self.columns, idx)
    }

    /// Make every column as long as `time` (padding with NaN / empty strings, or cutting
    /// extra rows), so a row index valid for one is valid for all. Parsers build tables
    /// that way; this protects against a table assembled by other code.
    pub fn fix_lengths(&mut self) {
        let n = self.time.len();
        for c in &mut self.columns {
            c.fix_length(n);
        }
    }

    /// In time order by the same rule `sort_by_time` uses ([`time_cmp`]: any NaN times last),
    /// so a sorted table never reads as unsorted again.
    pub fn is_time_sorted(&self) -> bool {
        self.time.windows(2).all(|w| time_cmp(w[0], w[1]).is_le())
    }

    /// Row index of the last sample at or before `t` (or the first row).
    pub fn index_at(&self, t: f64) -> Option<usize> {
        if self.time.is_empty() {
            return None;
        }
        if t.is_nan() {
            return None;
        }
        let i = self.time.partition_point(|&x| at_or_before(x, t));
        Some(i.saturating_sub(1))
    }
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub value: f64,
    pub default: Option<f64>,
    /// Every (time, value) the parameter took during the log.
    pub history: Vec<(f64, f64)>,
}

/// A parameter taking a new value during the log (not its first logged value).
#[derive(Debug, Clone, PartialEq)]
pub struct ParamChange {
    pub time: f64,
    pub name: String,
    pub old: f64,
    pub new: f64,
    /// Set by the firmware's own bookkeeping (see `is_automatic_param`), not by a person.
    pub automatic: bool,
}

/// Parameters the firmware always updates on its own while running: flight statistics,
/// ground pressure and airspeed offset calibrated at boot, and stored mission / fence /
/// rally item counts (which change with every upload). Their changes are rarely of
/// interest. `Log::is_automatic_param` adds those that are automatic only when a learning
/// option is on.
pub fn is_automatic_param(name: &str) -> bool {
    name.starts_with("STAT_")
        || matches!(name, "MIS_TOTAL" | "FENCE_TOTAL" | "RALLY_TOTAL" | "GND_ABS_PRESS" | "ARSPD_OFFSET")
        || (name.starts_with("BARO") && name.ends_with("_GND_PRESS"))
        || (name.starts_with("ARSPD") && name.ends_with("_OFFSET"))
}

impl Param {
    /// The value in effect at `t`, or `None` before the parameter was first logged.
    pub fn value_at(&self, t: f64) -> Option<f64> {
        if t.is_nan() {
            return None;
        }
        let i = self.history.partition_point(|h| at_or_before(h.0, t)).checked_sub(1)?;
        Some(self.history[i].1)
    }
}

#[derive(Debug, Clone)]
pub struct TextMsg {
    pub time: f64,
    pub severity: Option<u8>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    Event,
    Error,
    ErrorCleared,
    Arm,
    Disarm,
}

#[derive(Debug, Clone)]
pub struct Event {
    pub time: f64,
    pub kind: EventKind,
    pub desc: String,
}

#[derive(Debug, Clone)]
pub struct ModeChange {
    pub time: f64,
    pub num: u32,
    pub name: String,
    pub reason: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct MissionItem {
    pub seq: u32,
    pub cmd: u32,
    pub params: [f64; 4],
    pub lat: f64,
    pub lon: f64,
    pub alt: f64,
    pub frame: u32,
    /// Params 5 and 6 were logged or sent as integers, read into `lat` and `lon` as degrees
    /// × 1e7 (DataFlash, `MISSION_ITEM_INT`), not as plain numbers (`MISSION_ITEM`). A
    /// command with something else than a position there needs it to give them back.
    pub scaled: bool,
}

/// Items are equal when every field holds the same value, NaN included (NaN is a common
/// "unused" parameter): a mission logged twice is the same mission, also when it was sent
/// once in each message (`scaled`).
impl PartialEq for MissionItem {
    fn eq(&self, o: &Self) -> bool {
        let floats =
            |m: &Self| [m.params[0], m.params[1], m.params[2], m.params[3], m.lat, m.lon, m.alt].map(f64::to_bits);
        (self.seq, self.cmd, self.frame) == (o.seq, o.cmd, o.frame) && floats(self) == floats(o)
    }
}

impl MissionItem {
    /// A navigation command (`MAV_CMD_NAV_*`, below 100), which the vehicle flies to or
    /// through. Other commands with a position (`DO_SET_ROI`, `DO_SET_HOME`,
    /// `DO_LAND_START`, …) are not part of the flight path.
    pub fn is_nav(&self) -> bool {
        self.cmd < 100
    }

    pub fn has_position(&self) -> bool {
        (self.lat != 0.0 || self.lon != 0.0)
            && self.lat.is_finite()
            && self.lon.is_finite()
            && self.lat.abs() <= 90.0
            && self.lon.abs() <= 180.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    DataFlashBin,
    DataFlashText,
    Tlog,
    /// A table of numbers from anywhere (a thrust stand, a script), one message `CSV`.
    Csv,
}

/// The unit of a CSV file's time column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsvTimeUnit {
    Seconds,
    Millis,
    Micros,
    Nanos,
}

impl CsvTimeUnit {
    pub const ALL: [CsvTimeUnit; 4] =
        [CsvTimeUnit::Seconds, CsvTimeUnit::Millis, CsvTimeUnit::Micros, CsvTimeUnit::Nanos];

    /// Seconds per unit.
    pub fn scale(self) -> f64 {
        match self {
            CsvTimeUnit::Seconds => 1.0,
            CsvTimeUnit::Millis => 1e-3,
            CsvTimeUnit::Micros => 1e-6,
            CsvTimeUnit::Nanos => 1e-9,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CsvTimeUnit::Seconds => "s",
            CsvTimeUnit::Millis => "ms",
            CsvTimeUnit::Micros => "µs",
            CsvTimeUnit::Nanos => "ns",
        }
    }
}

/// Where a CSV file's times come from: a column (by its field name) in a unit, or, with
/// no column, the row number (one second a row).
#[derive(Clone, Debug, PartialEq)]
pub struct CsvTime {
    pub column: Option<String>,
    pub unit: CsvTimeUnit,
}

/// The character between a CSV file's cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsvDelimiter {
    Comma,
    Semicolon,
    Tab,
    Pipe,
    /// Runs of spaces (or tabs), as in a fixed-width table.
    Spaces,
}

impl CsvDelimiter {
    pub const ALL: [CsvDelimiter; 5] =
        [CsvDelimiter::Comma, CsvDelimiter::Semicolon, CsvDelimiter::Tab, CsvDelimiter::Pipe, CsvDelimiter::Spaces];

    pub fn label(self) -> &'static str {
        match self {
            CsvDelimiter::Comma => "Comma",
            CsvDelimiter::Semicolon => "Semicolon",
            CsvDelimiter::Tab => "Tab",
            CsvDelimiter::Pipe => "|",
            CsvDelimiter::Spaces => "Spaces",
        }
    }

    /// The character, for all but [`CsvDelimiter::Spaces`].
    pub fn char(self) -> Option<char> {
        match self {
            CsvDelimiter::Comma => Some(','),
            CsvDelimiter::Semicolon => Some(';'),
            CsvDelimiter::Tab => Some('\t'),
            CsvDelimiter::Pipe => Some('|'),
            CsvDelimiter::Spaces => None,
        }
    }
}

/// What a comma inside a CSV number means. Numbers are read with `.` decimals until the
/// user says: a comma can't be told apart reliably (`1,500` is 1.5 or 1500).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsvCommas {
    /// `1,5` is 1.5 (and `1.234,5` is 1234.5).
    Decimal,
    /// `1,500` is 1500 (and `1,234.5` is 1234.5).
    Thousands,
    /// Cells with commas are text.
    Text,
}

impl CsvCommas {
    pub const ALL: [CsvCommas; 3] = [CsvCommas::Decimal, CsvCommas::Thousands, CsvCommas::Text];

    pub fn label(self) -> &'static str {
        match self {
            CsvCommas::Decimal => "Decimal mark (1,5)",
            CsvCommas::Thousands => "Thousands (1,500)",
            CsvCommas::Text => "Not numbers",
        }
    }
}

/// How to read a CSV file: each `None` is found from the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CsvOptions {
    pub time: Option<CsvTime>,
    /// Lines to skip at the top (a title, a tool's preamble) before the header.
    pub skip: Option<usize>,
    pub delimiter: Option<CsvDelimiter>,
    /// What commas in numbers mean; `None` until the user says (cells with them are gaps).
    pub commas: Option<CsvCommas>,
}

#[derive(Debug, Clone)]
pub struct Log {
    pub path: Option<std::path::PathBuf>,
    pub format: LogFormat,
    pub file_size: u64,
    pub vehicle: VehicleType,
    pub firmware: Option<String>,
    pub board: Option<String>,
    pub messages: IndexMap<String, MsgTable>,
    pub params: IndexMap<String, Param>,
    /// Every parameter change in time order (from `params` histories).
    pub param_changes: Vec<ParamChange>,
    pub text: Vec<TextMsg>,
    pub events: Vec<Event>,
    pub modes: Vec<ModeChange>,
    /// Mission, fence and rally versions in time order (see `mission::versions`).
    pub plans: Plans,
    /// The mission item being executed, from when it started (`MISE`, `MISSION_CURRENT`).
    pub mission_seq: Vec<(f64, u32)>,
    /// Parse diagnostics: bytes skipped as corrupt etc.
    pub warnings: Vec<String>,
    /// What the parser noticed that is no problem: a last record cut off by the end of the file.
    pub remarks: Vec<String>,
    /// Names for discrete fields that the log's own format defines (MAVLink enums).
    /// DataFlash tables come from ArduPilot's log metadata instead, outside the log.
    pub enums: FieldEnums,
    /// Descriptions the log's own format gives its messages and fields (MAVLink), keyed by
    /// message type and field name (empty for the message itself). DataFlash descriptions
    /// come from ArduPilot's log metadata, outside the log.
    pub docs: HashMap<(String, String), String>,
    /// Approximate UTC Unix timestamp (seconds) at log time 0, if known.
    pub utc_start: Option<i64>,
    /// UTC Unix time (seconds, fractional) at log time 0: a log time plus this is the
    /// wall-clock time, to within GPS logging delay for DataFlash logs. `utc_start` is its
    /// whole seconds.
    pub utc_offset: Option<f64>,
    pub t_min: f64,
    pub t_max: f64,
    /// For a CSV file, how it was read: every choice filled in, guessed or not.
    pub csv: Option<CsvOptions>,
    /// What a parser keeps to redo part of its work without the file (a CSV file's
    /// columns, to time them by another), for that parser to read back.
    pub retained: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
    /// Every home position logged, in time order: found on first use (see `home_at`), which
    /// panes ask for every frame.
    homes: std::sync::OnceLock<Vec<(f64, f64, f64)>>,
}

impl Log {
    pub fn new(format: LogFormat) -> Self {
        Log {
            path: None,
            format,
            file_size: 0,
            vehicle: VehicleType::Unknown,
            firmware: None,
            board: None,
            messages: IndexMap::new(),
            params: IndexMap::new(),
            param_changes: Vec::new(),
            text: Vec::new(),
            events: Vec::new(),
            modes: Vec::new(),
            plans: Plans::default(),
            mission_seq: Vec::new(),
            warnings: Vec::new(),
            remarks: Vec::new(),
            enums: FieldEnums::new(),
            docs: HashMap::new(),
            utc_start: None,
            utc_offset: None,
            t_min: 0.0,
            t_max: 0.0,
            csv: None,
            retained: None,
            homes: std::sync::OnceLock::new(),
        }
    }

    pub fn duration(&self) -> f64 {
        (self.t_max - self.t_min).max(0.0)
    }

    /// Look up a table by name. `GPS` falls back to `GPS[0]` and vice versa.
    pub fn table(&self, name: &str) -> Option<&MsgTable> {
        if let Some(t) = self.messages.get(name) {
            return Some(t);
        }
        if let Some(base) = name.strip_suffix("[0]") {
            return self.messages.get(base);
        }
        if !name.contains('[') {
            return self.messages.get(&format!("{name}[0]"));
        }
        None
    }

    /// Resolve `MSG.Field` / `MSG[1].Field` to (table, column).
    /// (A copy for an f32 column: [`Log::field_column`] reads single values without one.)
    pub fn field(&self, path: &str) -> Option<(&MsgTable, Cow<'_, [f64]>)> {
        let (t, c) = self.field_column(path)?;
        Some((t, c.as_num()?))
    }

    /// Resolve `MSG.Field` / `MSG[1].Field` to (table, column), any column type.
    pub fn field_column(&self, path: &str) -> Option<(&MsgTable, &Column)> {
        let (msg, field) = path.rsplit_once('.')?;
        let t = self.table(msg)?;
        Some((t, t.columns.get(t.field_index(field)?)?))
    }

    /// Whether `MSG.Field` names a numeric field (without copying it).
    pub fn has_field(&self, path: &str) -> bool {
        self.field_column(path).is_some_and(|(_, c)| c.is_num())
    }

    /// Flight mode active at time `t`.
    pub fn mode_at(&self, t: f64) -> Option<&ModeChange> {
        if t.is_nan() {
            return None;
        }
        let i = self.modes.partition_point(|m| at_or_before(m.time, t)).checked_sub(1)?;
        self.modes.get(i)
    }

    /// Sort every table by time (once; later calls find nothing to do). Run this before
    /// deriving modes, events and parameter histories, which assume time order.
    pub fn sort_tables(&mut self) {
        use rayon::prelude::*;
        let mut tables: Vec<&mut MsgTable> = self.messages.values_mut().collect();
        let unsorted: Vec<String> = tables
            .par_iter_mut()
            .filter_map(|t| {
                t.fix_lengths();
                if t.is_time_sorted() {
                    return None;
                }
                let back = t.time.windows(2).map(|w| w[0] - w[1]).fold(0.0, f64::max);
                t.sort_by_time();
                // ArduPilot writes a format's own description after ones it depends on, timed
                // later: a few microseconds out of order in most logs, and no flight data.
                if matches!(t.base.as_str(), "FMT" | "FMTU") {
                    return None;
                }
                Some(format!("{} (back {} s)", t.name, fmt_sig(back, 3)))
            })
            .collect();
        if !unsorted.is_empty() {
            const NAMED: usize = 5;
            let more = match unsorted.len().saturating_sub(NAMED) {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            let named = unsorted[..unsorted.len().min(NAMED)].join(", ");
            self.warnings.push(format!("Rows with out-of-order timestamps were sorted: {named}{more}"));
        }
    }

    /// Sort tables by name and compute the time range.
    pub fn finalize(&mut self) {
        self.messages.sort_by(|a, _, b, _| natural_cmp(a, b));
        self.sort_tables();
        // Zero-time metadata and times that aren't numbers don't count. (In parts, on every
        // core: a raw IMU log has tens of millions of rows.)
        let span = {
            use rayon::prelude::*;
            let parts: Vec<&[f64]> = self.messages.values().flat_map(|t| t.time.chunks(1 << 20)).collect();
            parts
                .into_par_iter()
                .map(|times| {
                    let mut s = TimeSpan::default();
                    for &x in times {
                        s.add(x);
                    }
                    s
                })
                .reduce(TimeSpan::default, |mut a, b| {
                    a.merge(b);
                    a
                })
        };
        if let Some((lo, hi, outliers)) = span.range() {
            if outliers > 0 {
                self.warnings.push(format!(
                    "{outliers} row(s) have timestamps far from the rest of the log (corrupt?) and are left \
                     out of its time range"
                ));
            }
            self.t_min = lo;
            self.t_max = hi;
        }
        self.text.sort_by(|a, b| time_cmp(a.time, b.time));
        // Without MISE or CMD execution rows (LOG_BITMASK's CMD bit off), the "Mission: N …"
        // status texts are the only record of the item being flown.
        if self.mission_seq.is_empty() {
            self.mission_seq = self.mission_seq_from_text();
        }
        self.events.sort_by(|a, b| time_cmp(a.time, b.time));
        self.modes.sort_by(|a, b| time_cmp(a.time, b.time));
        // Looked up by time (partition_point, windows): rows can arrive out of order.
        self.mission_seq.sort_by(|a, b| time_cmp(a.0, b.0));
        for p in self.params.values_mut() {
            p.history.sort_by(|a, b| time_cmp(a.0, b.0));
            // Rows that arrived out of order can leave the same value twice in a row: one
            // value, not a change from it to itself.
            p.history.dedup_by(|later, earlier| later.1.to_bits() == earlier.1.to_bits());
            // The value at the end of the log is the latest one.
            if let Some(&(_, v)) = p.history.last() {
                p.value = v;
            }
        }
        let changes: Vec<ParamChange> = self
            .params
            .values()
            .flat_map(|p| {
                let automatic = self.is_automatic_param(&p.name);
                p.history.windows(2).map(move |w| ParamChange {
                    time: w[1].0,
                    name: p.name.clone(),
                    old: w[0].1,
                    new: w[1].1,
                    automatic,
                })
            })
            .collect();
        self.param_changes = changes;
        self.param_changes.sort_by(|a, b| time_cmp(a.time, b.time));
    }

    /// Whether the firmware updates this parameter itself in this log: always for
    /// `is_automatic_param`, and for magnetic declination and hover throttle when their
    /// learning options are on (`COMPASS_AUTODEC`, `MOT_HOVER_LEARN` = 2, learn and save).
    pub fn is_automatic_param(&self, name: &str) -> bool {
        let on = |p: &str, f: fn(f64) -> bool| self.params.get(p).is_some_and(|p| f(p.value));
        is_automatic_param(name)
            || (name == "COMPASS_DEC" && on("COMPASS_AUTODEC", |v| v != 0.0))
            || (name == "MOT_THST_HOVER" && on("MOT_HOVER_LEARN", |v| v == 2.0))
    }

    /// Home (lat, lon) in effect at `t`: the last one logged by then, or the first logged
    /// if `t` is earlier. From DataFlash `ORGN` rows of type 1 (home, not the EKF origin) or
    /// MAVLink `HOME_POSITION`. The positions are read on the first call, so call it only
    /// once the tables are complete.
    pub fn home_at(&self, t: f64) -> Option<(f64, f64)> {
        if t.is_nan() {
            return None;
        }
        let homes = self.homes.get_or_init(|| self.find_homes());
        let first = homes.first()?;
        let i = homes.partition_point(|h| h.0 <= t);
        let h = i.checked_sub(1).map_or(first, |i| &homes[i]);
        Some((h.1, h.2))
    }

    /// Every home position in the tables as (time, lat, lon), in time order (rows with the
    /// same time in the order found). Read once, after the tables are complete.
    fn find_homes(&self) -> Vec<(f64, f64, f64)> {
        let mut homes = Vec::new();
        for tb in self.messages.values() {
            let (lat, lon, ty, scale) = match tb.base.as_str() {
                "ORGN" => (tb.num("Lat"), tb.num("Lng"), tb.num("Type"), 1.0),
                "HOME_POSITION" => (tb.num("latitude"), tb.num("longitude"), None, 1e-7),
                _ => continue,
            };
            let (Some(lat), Some(lon)) = (lat, lon) else { continue };
            for i in 0..lat.len().min(lon.len()).min(tb.time.len()) {
                if ty.as_ref().is_some_and(|ty| ty.get(i) != Some(&1.0)) {
                    continue;
                }
                let (la, lo, ti) = (lat[i] * scale, lon[i] * scale, tb.time[i]);
                if (la == 0.0 && lo == 0.0) || !la.is_finite() || !lo.is_finite() || !ti.is_finite() {
                    continue;
                }
                homes.push((ti, la, lo));
            }
        }
        homes.sort_by(|a, b| a.0.total_cmp(&b.0));
        homes
    }

    /// A parameter's value in effect at `t` (its first value before it was logged).
    pub fn param_at(&self, name: &str, t: f64) -> Option<f64> {
        let p = self.params.get(name)?;
        p.value_at(t).or(p.history.first().map(|h| h.1)).or(Some(p.value))
    }

    /// The mission item being executed at `t`.
    pub fn mission_seq_at(&self, t: f64) -> Option<u32> {
        if t.is_nan() {
            return None;
        }
        let i = self.mission_seq.partition_point(|(st, _)| at_or_before(*st, t)).checked_sub(1)?;
        Some(self.mission_seq[i].1)
    }

    /// Navigation items started, from ArduPilot's "Mission: N <cmd>" texts. DO commands
    /// (looked up in the mission in effect) are left out: they run alongside the nav item
    /// and are announced after it, so counting them would step the sequence backwards.
    fn mission_seq_from_text(&self) -> Vec<(f64, u32)> {
        let missions = self.plans.get(PlanKind::Mission);
        self.text
            .iter()
            .filter_map(|m| {
                let rest = m.text.strip_prefix("Mission: ")?;
                let seq: u32 = rest.split_whitespace().next()?.parse().ok()?;
                let item = self
                    .plans
                    .at(PlanKind::Mission, m.time)
                    .and_then(|k| missions[k].items.iter().find(|i| i.seq == seq));
                if item.is_some_and(|i| !i.is_nav()) {
                    return None;
                }
                Some((m.time, seq))
            })
            .collect()
    }

    /// Store versions of a mission, fence or rally list from logged rows, with an event
    /// for each version.
    pub fn set_plan(&mut self, kind: PlanKind, rows: Vec<MissionRow>) {
        self.set_plan_versions(kind, mission::versions(rows));
    }

    /// [`Log::set_plan`] for versions already built.
    fn set_plan_versions(&mut self, kind: PlanKind, versions: Vec<Mission>) {
        let n = versions.len();
        for (k, m) in versions.iter().enumerate() {
            let which = if n == 1 { String::new() } else { format!(" {} of {n}", k + 1) };
            let desc = format!("{}{which}: {} items", kind.label(), m.items.len());
            self.events.push(Event { time: m.time, kind: EventKind::Event, desc });
        }
        self.plans.set(kind, versions);
    }

    /// Build params / text / modes / events / mission from DataFlash-style tables
    /// (PARM, MSG, MODE, EV, ERR, ARM, CMD, MISE, VER).
    pub fn derive_from_dataflash_tables(&mut self) {
        // Everything below reads rows in time order.
        self.sort_tables();
        // IMU batch samples, unpacked into one series per sensor and axis.
        if let (Some(h), Some(d)) = (self.messages.get("ISBH"), self.messages.get("ISBD")) {
            for t in batch::tables(h, d) {
                self.messages.insert(t.name.clone(), t);
            }
        }
        // Messages first: they identify the vehicle.
        if let Some(t) = self.messages.get("MSG") {
            if let Some(col) = t.str("Message") {
                for (i, s) in col.iter().enumerate() {
                    self.text.push(TextMsg { time: t.time[i], severity: None, text: s.clone() });
                }
            }
        }
        for m in &self.text {
            if self.firmware.is_none() {
                let v = VehicleType::from_firmware_string(&m.text);
                if v != VehicleType::Unknown {
                    self.vehicle = v;
                    self.firmware = Some(m.text.clone());
                }
            }
        }
        if let Some(t) = self.messages.get("VER") {
            if !t.is_empty() {
                if self.vehicle == VehicleType::Unknown {
                    if let Some(bu) = t.num("BU") {
                        self.vehicle = VehicleType::from_apm_build(bu[0] as i64);
                    }
                }
                if self.firmware.is_none() {
                    if let Some(fws) = t.str("FWS") {
                        self.firmware = Some(fws[0].clone());
                    }
                }
            }
        }
        if self.board.is_none() {
            // ChibiOS boards log "<BoardName> <24-hex-digit UID>" at startup.
            self.board = self.text.iter().take(40).find_map(|m| {
                let (name, uid) = m.text.split_once(' ')?;
                let uid = uid.trim();
                (uid.len() >= 24 && uid.chars().all(|c| c.is_ascii_hexdigit() || c == ' ')).then(|| name.to_string())
            });
        }
        if self.board.is_none() {
            if let Some(bt) = self.messages.get("VER").and_then(|t| t.num_at("BT", 0)) {
                self.board = Some(format!("board type {}", bt as i64));
            }
        }

        if let Some(t) = self.messages.get("PARM") {
            if let (Some(names), Some(vals)) = (t.str("Name"), t.num("Value")) {
                let defs = t.num("Default");
                for i in 0..names.len() {
                    // Looked up first: most rows repeat a name, and only a new one needs owning.
                    if !self.params.contains_key(&names[i]) {
                        let name = names[i].clone();
                        self.params
                            .insert(name.clone(), Param { name, value: vals[i], default: None, history: Vec::new() });
                    }
                    let p = self.params.get_mut(&names[i]).expect("inserted above");
                    if p.history.last().map(|h| h.1.to_bits()) != Some(vals[i].to_bits()) {
                        p.history.push((t.time[i], vals[i]));
                    }
                    p.value = vals[i];
                    if let Some(d) = &defs {
                        if d[i].is_finite() {
                            p.default = Some(d[i]);
                        }
                    }
                }
            }
        }
        self.params.sort_keys();

        if let Some(t) = self.messages.get("MODE") {
            let num = t.num("ModeNum").or_else(|| t.num("Mode"));
            let rsn = t.num("Rsn");
            if let Some(num) = num {
                for i in 0..num.len() {
                    let n = num[i] as u32;
                    // The log-start writer runs again after each mission / fence / rally
                    // upload and logs the current mode again: that is not a change.
                    if self.modes.last().is_some_and(|m| m.num == n) {
                        continue;
                    }
                    self.modes.push(ModeChange {
                        time: t.time[i],
                        num: n,
                        name: self.vehicle.mode_name(n),
                        reason: rsn.as_ref().map(|r| r[i] as u32),
                    });
                }
            }
        }

        if let Some(t) = self.messages.get("EV") {
            if let Some(ids) = t.num("Id") {
                for (i, &id) in ids.iter().enumerate() {
                    let id = id as u32;
                    let kind = match id {
                        10 => EventKind::Arm,
                        11 => EventKind::Disarm,
                        _ => EventKind::Event,
                    };
                    self.events.push(Event { time: t.time[i], kind, desc: vehicle::event_name(id) });
                }
            }
        }
        if let Some(t) = self.messages.get("ERR") {
            if let (Some(ss), Some(ec)) = (t.num("Subsys"), t.num("ECode")) {
                for i in 0..ss.len() {
                    let (s, e) = (ss[i] as u32, ec[i] as u32);
                    let kind = if vehicle::error_cleared(s, e) { EventKind::ErrorCleared } else { EventKind::Error };
                    self.events.push(Event { time: t.time[i], kind, desc: vehicle::error_desc(s, e, self.vehicle) });
                }
            }
        }
        if let Some(t) = self.messages.get("ARM") {
            // An ARM table with no rows says nothing: keep EV's arm events.
            if let Some(st) = t.num("ArmState").filter(|st| !st.is_empty()) {
                let forced = t.num("Forced");
                let method = t.num("Method");
                // ARM duplicates EV arm/disarm; replace those for richer info.
                self.events.retain(|e| !matches!(e.kind, EventKind::Arm | EventKind::Disarm));
                for i in 0..st.len() {
                    let armed = st[i] != 0.0;
                    let mut desc = if armed { "ARMED".to_string() } else { "DISARMED".to_string() };
                    if let Some(m) = &method {
                        desc.push_str(&format!(" (method {})", m[i] as i64));
                    }
                    if forced.as_ref().is_some_and(|f| f[i] != 0.0) {
                        desc.push_str(" FORCED");
                    }
                    self.events.push(Event {
                        time: t.time[i],
                        kind: if armed { EventKind::Arm } else { EventKind::Disarm },
                        desc,
                    });
                }
            }
        }

        // A row's value in an optional column (0 when the column isn't logged).
        let at = |c: &Option<Cow<[f64]>>, i: usize| c.as_ref().map_or(0.0, |c| c[i]);
        if let Some(t) = self.messages.get("CMD") {
            let g = |n: &str| t.num(n);
            if let (Some(cnum), Some(cid)) = (g("CNum"), g("CId")) {
                // Columns found once, not per row.
                let [p1, p2, p3, p4, lat, lng, alt, frame] =
                    ["Prm1", "Prm2", "Prm3", "Prm4", "Lat", "Lng", "Alt", "Frame"].map(g);
                let tot = g("CTot");
                let rows = (0..cnum.len())
                    .map(|i| MissionRow {
                        time: t.time[i],
                        total: tot.as_ref().map(|c| c[i] as u32),
                        transfer: None,
                        item: MissionItem {
                            seq: cnum[i] as u32,
                            cmd: cid[i] as u32,
                            params: [at(&p1, i), at(&p2, i), at(&p3, i), at(&p4, i)],
                            lat: at(&lat, i),
                            lon: at(&lng, i),
                            alt: at(&alt, i),
                            frame: at(&frame, i) as u32,
                            scaled: true,
                        },
                    })
                    .collect::<Vec<_>>();
                // Without MISE (before 4.6), the items executed are CMD rows too: from the
                // same pass that builds the versions.
                if self.messages.contains_key("MISE") {
                    self.set_plan(PlanKind::Mission, rows);
                } else {
                    let (versions, executed) = mission::versions_and_executed(rows);
                    self.mission_seq = executed;
                    self.set_plan_versions(PlanKind::Mission, versions);
                }
            }
        }
        if let Some(t) = self.messages.get("FNCE") {
            let g = |n: &str| t.num(n);
            if let (Some(seq), Some(ty)) = (g("Seq"), g("Type")) {
                let [lat, lng, count, radius] = ["Lat", "Lng", "Count", "Radius"].map(g);
                let tot = g("Tot");
                let rows = (0..seq.len())
                    .filter_map(|i| {
                        let item = mission::fence_item(
                            seq[i] as u32,
                            ty[i] as u32,
                            at(&lat, i),
                            at(&lng, i),
                            at(&count, i),
                            at(&radius, i),
                        )?;
                        Some(MissionRow {
                            time: t.time[i],
                            total: tot.as_ref().map(|c| c[i] as u32),
                            transfer: None,
                            item,
                        })
                    })
                    .collect();
                self.set_plan(PlanKind::Fence, rows);
            }
        }
        if let Some(t) = self.messages.get("RALY") {
            let g = |n: &str| t.num(n);
            if let Some(seq) = g("Seq") {
                let [lat, lng, alt, flags] = ["Lat", "Lng", "Alt", "Flags"].map(g);
                let tot = g("Tot");
                let rows = (0..seq.len())
                    .map(|i| MissionRow {
                        time: t.time[i],
                        total: tot.as_ref().map(|c| c[i] as u32),
                        transfer: None,
                        item: mission::rally_item(
                            seq[i] as u32,
                            at(&lat, i),
                            at(&lng, i),
                            at(&alt, i),
                            at(&flags, i) as u32,
                        ),
                    })
                    .collect();
                self.set_plan(PlanKind::Rally, rows);
            }
        }
        if let Some(t) = self.messages.get("MISE") {
            if let Some(cnum) = t.num("CNum") {
                self.mission_seq = t.time.iter().zip(cnum.iter()).map(|(&tm, &n)| (tm, n as u32)).collect();
            }
        }
        // The first receiver that had a time: another may never have had a fix.
        if self.utc_offset.is_none() {
            let first = ["GPS", "GPS[0]"].into_iter().filter_map(|n| self.messages.get(n));
            self.utc_offset = first.chain(self.messages.values().filter(|t| t.base == "GPS")).find_map(gps_utc_offset);
        }
        if self.utc_start.is_none() {
            self.utc_start = self.utc_offset.map(|o| o.floor() as i64);
        }
    }
}

/// UTC at log time 0 (Unix seconds), from a GPS table's week and ms of week, if it has any.
/// GPS epoch is 1980-01-06 00:00:00 UTC (315_964_800); GPS time is ahead of UTC by the leap
/// seconds since then ([`gps_leap`]). The median over every valid sample, so one glitch or a
/// lagging first fix doesn't set it.
fn gps_utc_offset(t: &MsgTable) -> Option<f64> {
    // (Week and TimeMS before firmware logged TimeUS)
    let (gwk, gms) = (t.num("GWk").or_else(|| t.num("Week"))?, t.num("GMS").or_else(|| t.num("TimeMS"))?);
    let mut d: Vec<f64> = (0..gwk.len().min(gms.len()).min(t.time.len()))
        .filter(|&i| {
            gwk[i].is_finite() && gwk[i] > 0.0 && (0.0..604_800_000.0).contains(&gms[i]) && t.time[i].is_finite()
        })
        .map(|i| {
            let gps = 315_964_800.0 + gwk[i].trunc() * 604_800.0 + gms[i] / 1000.0;
            gps - gps_leap(gps) - t.time[i]
        })
        .collect();
    d.sort_by(f64::total_cmp);
    d.get(d.len() / 2).copied()
}

/// Seconds GPS time is ahead of UTC at a time given as Unix seconds counted in GPS time.
/// A new leap second would be added here; none has been since 2017.
fn gps_leap(gps_unix: f64) -> f64 {
    // (UTC date the count took effect, in Unix seconds; GPS minus UTC from then)
    const STEPS: [(f64, f64); 4] =
        [(1_483_228_800.0, 18.0), (1_435_708_800.0, 17.0), (1_341_100_800.0, 16.0), (1_230_768_000.0, 15.0)];
    STEPS.iter().find(|(at, n)| gps_unix - n >= *at).map_or(14.0, |s| s.1)
}

/// Compare names so that `"IMU[2]"` < `"IMU[10]"`, `"HEARTBEAT[1:1]"` < `"HEARTBEAT[255:190]"` and
/// "RCOU" sorts alphabetically: a name without an instance first. Different names never
/// compare equal, so the order does not depend on the order the tables were found in.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (ab, ai) = split_instance(a);
    let (bb, bi) = split_instance(b);
    ab.cmp(bb)
        .then_with(|| match (ai, bi) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => {
                // Each `:`-separated part as a number where it is one (compared lazily: this
                // runs for every comparison of a sort).
                fn key(s: &str) -> impl Iterator<Item = (i64, &str)> {
                    s.split(':').map(|p| p.trim().parse().map_or((i64::MAX, p), |n| (n, "")))
                }
                key(x).cmp(key(y))
            }
        })
        .then_with(|| a.cmp(b))
}

/// A name's base and the text inside its brackets: "IMU[2]" is ("IMU", Some("2")).
fn split_instance(s: &str) -> (&str, Option<&str>) {
    match s.find('[') {
        Some(open) => (&s[..open], Some(s[open + 1..].trim_end_matches(']'))),
        None => (s, None),
    }
}

/// The time range of a log's rows, ignoring isolated timestamps: a corrupt row can carry
/// any time (10¹² s has been seen), and one such row must not stretch the log's range.
/// A time counts once [`TimeSpan::SUPPORT`] rows share its [`TimeSpan::BUCKET_S`]-second
/// span, or lies near times that do; real data, even after a gap in logging, is far denser
/// than that.
#[derive(Default)]
pub struct TimeSpan {
    /// Per bucket: rows, earliest and latest time.
    buckets: std::collections::BTreeMap<i64, (u32, f64, f64)>,
    /// The bucket being filled (rows mostly arrive in time order).
    cur: Option<(i64, u32, f64, f64)>,
}

impl TimeSpan {
    pub const BUCKET_S: f64 = 10.0;
    pub const SUPPORT: u32 = 3;
    pub const FAR_S: f64 = 3600.0;

    pub fn add(&mut self, t: f64) {
        if !(t.is_finite() && t > 0.0) {
            return;
        }
        let q = t / Self::BUCKET_S;
        // Past i64's range `as` would put every such time in one bucket at i64::MAX, and
        // three corrupt rows would then pass for supported data: give each its own bucket,
        // keyed below every real one (real times are positive).
        let b = if q < i64::MAX as f64 { q.floor() as i64 } else { -1 - (t.to_bits() >> 1) as i64 };
        match &mut self.cur {
            Some((cb, n, lo, hi)) if *cb == b => {
                *n += 1;
                *lo = lo.min(t);
                *hi = hi.max(t);
            }
            _ => {
                self.flush();
                self.cur = Some((b, 1, t, t));
            }
        }
    }

    fn flush(&mut self) {
        if let Some((b, n, lo, hi)) = self.cur.take() {
            let e = self.buckets.entry(b).or_insert((0, f64::INFINITY, f64::NEG_INFINITY));
            e.0 += n;
            e.1 = e.1.min(lo);
            e.2 = e.2.max(hi);
        }
    }

    /// `(first, last, rows left out)`. Thin buckets count unless they lie far outside the
    /// well-supported data (more than [`TimeSpan::FAR_S`] or the data's own duration away),
    /// so a sparse log keeps all its rows.
    pub fn range(mut self) -> Option<(f64, f64, usize)> {
        self.flush();
        let hull = |it: &mut dyn Iterator<Item = &(u32, f64, f64)>| {
            it.fold((f64::INFINITY, f64::NEG_INFINITY), |a, b| (a.0.min(b.1), a.1.max(b.2)))
        };
        let (slo, shi) = hull(&mut self.buckets.values().filter(|b| b.0 >= Self::SUPPORT));
        if !slo.is_finite() {
            let (lo, hi) = hull(&mut self.buckets.values());
            return lo.is_finite().then_some((lo, hi, 0));
        }
        let far = Self::FAR_S.max(shi - slo);
        let keep = |b: &&(u32, f64, f64)| b.0 >= Self::SUPPORT || (b.1 > slo - far && b.2 < shi + far);
        let (lo, hi) = hull(&mut self.buckets.values().filter(keep));
        let out = self.buckets.values().filter(|b| !keep(b)).map(|b| b.0 as usize).sum();
        Some((lo, hi, out))
    }

    /// Add another span's times, as if each had been added here (in any order: the
    /// result is the same).
    pub fn merge(&mut self, mut other: TimeSpan) {
        self.flush();
        other.flush();
        for (b, (n, lo, hi)) in other.buckets {
            let e = self.buckets.entry(b).or_insert((0, f64::INFINITY, f64::NEG_INFINITY));
            e.0 += n;
            e.1 = e.1.min(lo);
            e.2 = e.2.max(hi);
        }
    }
}

#[cfg(test)]
mod tests {
    /// A lazy source over columns held in memory, counting what it decodes and reorders.
    struct Held {
        cols: Vec<super::Column>,
        decoded: std::sync::atomic::AtomicUsize,
        taken: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl super::ColumnSource for Held {
        fn decode(&self, field: usize) -> super::Column {
            self.decoded.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.cols[field].clone()
        }
        fn take(&self, idx: &[usize]) -> std::sync::Arc<dyn super::ColumnSource> {
            self.taken.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::sync::Arc::new(Held {
                cols: self.cols.iter().map(|c| c.take(idx)).collect(),
                decoded: Default::default(),
                taken: self.taken.clone(),
            })
        }
    }

    /// A lazy column reads as the column it decodes to, decodes once and only when read,
    /// and a table's lazy columns are reordered by one reordering of their source.
    #[test]
    fn lazy_columns() {
        use super::*;
        use std::sync::atomic::Ordering::Relaxed;
        use std::sync::Arc;
        let eager = vec![Column::Num(vec![3.0, 1.0, 2.0]), Column::Str(vec!["c".into(), "a".into(), "b".into()])];
        let taken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let held = Arc::new(Held { cols: eager.clone(), decoded: Default::default(), taken: taken.clone() });
        let source: Arc<dyn ColumnSource> = held.clone();
        let lazy = vec![Column::lazy(source.clone(), 0, 3, true), Column::lazy(source, 1, 3, false)];
        // Known without decoding.
        assert!(lazy[0].is_num() && !lazy[1].is_num());
        assert_eq!((lazy[0].len(), lazy[1].len()), (3, 3));
        assert_eq!(held.decoded.load(Relaxed), 0);
        // Read as the decoded column, decoded once.
        assert_eq!(lazy[0].as_num().unwrap().as_ref(), &[3.0, 1.0, 2.0]);
        assert_eq!(lazy[0].num_at(1), Some(1.0));
        assert_eq!(lazy[1].as_str().unwrap(), &["c", "a", "b"]);
        assert_eq!(lazy[1].display(2), "b");
        assert_eq!(held.decoded.load(Relaxed), 2);
        assert!(lazy[0].is_decoded() && matches!(lazy[0].resolved(), Column::Num(_)));
        assert_eq!(format!("{lazy:?}"), format!("{eager:?}"));

        // Sorting by time: one reordering of the source for both columns, nothing decoded.
        let fresh = |taken: &Arc<std::sync::atomic::AtomicUsize>| {
            let s: Arc<dyn ColumnSource> =
                Arc::new(Held { cols: eager.clone(), decoded: Default::default(), taken: taken.clone() });
            MsgTable {
                name: "T".into(),
                base: "T".into(),
                columns: vec![Column::lazy(s.clone(), 0, 3, true), Column::lazy(s, 1, 3, false)],
                time: vec![3.0, 1.0, 2.0],
                ..Default::default()
            }
        };
        let mut t = fresh(&taken);
        t.sort_by_time();
        assert_eq!(taken.load(Relaxed), 1);
        assert!(t.columns.iter().all(|c| !c.is_decoded()));
        assert_eq!(t.time, vec![1.0, 2.0, 3.0]);
        assert_eq!(t.num("x"), None);
        assert_eq!(t.columns[0].as_num().unwrap().as_ref(), &[1.0, 2.0, 3.0]);
        assert_eq!(t.columns[1].as_str().unwrap(), &["a", "b", "c"]);
        // A column already decoded is reordered from its decoded rows, not decoded again.
        let mut t = fresh(&taken);
        let before = taken.load(Relaxed);
        assert_eq!(t.columns[0].num_at(0), Some(3.0));
        t.sort_by_time();
        assert_eq!(taken.load(Relaxed), before + 1);
        assert!(t.columns[0].is_decoded() && !t.columns[1].is_decoded());
        assert_eq!(t.columns[0].as_num().unwrap().as_ref(), &[1.0, 2.0, 3.0]);
        assert_eq!(t.columns[1].as_str().unwrap(), &["a", "b", "c"]);

        // A table whose times are longer than its lazy columns: padded, as an eager one is.
        let mut t = fresh(&taken);
        t.time.push(4.0);
        t.fix_lengths();
        assert_eq!(t.columns[0].len(), 4);
        assert!(t.columns[0].num_at(3).unwrap().is_nan());
        // Taking rows past a lazy column's end decodes it and pads, too.
        let past = Column::lazy(
            Arc::new(Held { cols: eager.clone(), decoded: Default::default(), taken: taken.clone() }),
            0,
            3,
            true,
        )
        .take(&[2, 5]);
        assert_eq!(past.num_at(0), Some(2.0));
        assert!(past.num_at(1).unwrap().is_nan());
    }

    #[test]
    fn mission_seq_falls_back_to_status_text() {
        use super::*;
        let item =
            |seq, cmd| MissionItem { seq, cmd, params: [0.0; 4], lat: 0.0, lon: 0.0, alt: 0.0, frame: 0, scaled: true };
        let mut log = Log::new(LogFormat::DataFlashBin);
        let items = vec![item(0, 16), item(1, 22), item(2, 16), item(3, 178), item(4, 205), item(5, 16)];
        log.plans.set(PlanKind::Mission, vec![Mission { time: 1.0, items }]);
        for (t, s) in [
            (5.0, "Mission: 1 Takeoff"),
            (6.0, "Mission: 3 ChangeSpeed"),
            (6.1, "Mission: 5 WP"),
            (6.2, "Mission: 4 MountControl"),
            (9.0, "Mission complete"),
        ] {
            log.text.push(TextMsg { time: t, severity: None, text: s.into() });
        }
        log.finalize();
        assert_eq!(log.mission_seq, [(5.0, 1), (6.1, 5)]);
    }

    #[test]
    fn natural_order_is_total() {
        let mut v = ["HEARTBEAT[255:190]", "IMU[10]", "HEARTBEAT", "IMU[2]", "HEARTBEAT[1:1]", "HEARTBEAT[1:100]"];
        v.sort_by(|a, b| super::natural_cmp(a, b));
        assert_eq!(v, ["HEARTBEAT", "HEARTBEAT[1:1]", "HEARTBEAT[1:100]", "HEARTBEAT[255:190]", "IMU[2]", "IMU[10]"]);
    }

    #[test]
    fn time_span_ignores_isolated_timestamps() {
        let mut s = TimeSpan::default();
        for i in 0..1000 {
            s.add(5.0 + i as f64 * 0.1); // 5–104.9 s at 10 Hz
        }
        s.add(161664493203.0); // corrupt rows
        s.add(7.0e12);
        s.add(0.0); // not a time
        s.add(110.01); // a thin bucket near the data: real
        s.add(3000.0); // and still near enough to count
        assert_eq!(s.range(), Some((5.0, 3000.0, 2)));
        // Times past i64's range in buckets: three of them are three outliers, not one
        // supported bucket at i64::MAX.
        let mut s = TimeSpan::default();
        for i in 0..100 {
            s.add(5.0 + i as f64);
        }
        for t in [1e20, 2e20, 3e20] {
            s.add(t);
        }
        assert_eq!(s.range(), Some((5.0, 104.0, 3)));
        let mut sparse = TimeSpan::default();
        sparse.add(1.0);
        sparse.add(500.0);
        assert_eq!(sparse.range(), Some((1.0, 500.0, 0)), "nothing supported: all rows count");
        // Merged in parts, in any order, the same as added in one.
        let times: Vec<f64> = (0..1000).map(|i| 5.0 + i as f64 * 0.1).chain([7.0e12, 0.0, 3000.0, 1e20]).collect();
        let mut whole = TimeSpan::default();
        times.iter().for_each(|&t| whole.add(t));
        let mut merged = TimeSpan::default();
        for part in times.chunks(7).rev() {
            let mut s = TimeSpan::default();
            part.iter().for_each(|&t| s.add(t));
            merged.merge(s);
        }
        assert_eq!(merged.range(), whole.range());
    }

    #[test]
    fn significant_digits() {
        use super::fmt_sig;
        assert_eq!(fmt_sig(0.0, 5), "0");
        assert_eq!(fmt_sig(14.008345, 5), "14.008");
        assert_eq!(fmt_sig(-66.8821, 5), "-66.882");
        assert_eq!(fmt_sig(52.3, 5), "52.3");
        assert_eq!(fmt_sig(123456.7, 5), "123457");
        assert_eq!(fmt_sig(0.000123456, 5), "0.00012346");
        assert_eq!(fmt_sig(3.2e-6, 5), "3.2000e-6");
        assert_eq!(fmt_sig(-1.5e-9, 4), "-1.500e-9");
        assert_eq!(fmt_sig(2.5e12, 4), "2.500e12");
        assert_eq!(fmt_sig(f64::NAN, 5), "NaN");
    }

    use super::*;
    #[test]
    fn natural_sort() {
        assert!(natural_cmp("IMU[2]", "IMU[10]").is_lt());
        assert!(natural_cmp("IMU", "IMU[0]").is_lt());
        assert!(natural_cmp("ATT", "BAT").is_lt());
    }

    #[test]
    fn derives_utc_start_from_gps_week_and_ms() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "GPS".into(),
            MsgTable {
                name: "GPS".into(),
                base: "GPS".into(),
                instance: None,
                fields: vec![
                    FieldMeta { name: "GWk".into(), ..Default::default() },
                    FieldMeta { name: "GMS".into(), ..Default::default() },
                ],
                // Week 2397, 500_000 s into week (minus 18 s leap seconds) at t = 12 s.
                columns: vec![Column::Num(vec![0.0, 2397.0]), Column::Num(vec![0.0, 500_000_000.0])],
                time: vec![1.0, 12.0],
            },
        );
        log.derive_from_dataflash_tables();
        let expected = 315_964_800i64 + 2397 * 604_800 + 500_000 - 18 - 12;
        assert_eq!(log.utc_start, Some(expected));
        assert_eq!(log.utc_offset, Some(expected as f64));
    }
    /// The first receiver never had a time: the second's is used.
    #[test]
    fn utc_from_whichever_gps_had_a_fix() {
        let gps = |k: i64, week: f64| MsgTable {
            name: format!("GPS[{k}]"),
            base: "GPS".into(),
            instance: Some(k),
            fields: ["GWk", "GMS"].map(|n| FieldMeta { name: n.into(), ..Default::default() }).into(),
            columns: vec![Column::Num(vec![week; 2]), Column::Num(vec![500_000_000.0, 500_001_000.0])],
            time: vec![12.0, 13.0],
        };
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert("GPS[0]".into(), gps(0, 0.0));
        log.messages.insert("GPS[1]".into(), gps(1, 2397.0));
        log.derive_from_dataflash_tables();
        assert_eq!(log.utc_offset, Some((315_964_800i64 + 2397 * 604_800 + 500_000 - 18 - 12) as f64));
    }

    /// Rows sorted by time are warned about by name, but not the format descriptions, which
    /// ArduPilot itself writes out of order.
    #[test]
    fn out_of_order_types_are_named() {
        let warnings = |names: &[&str]| {
            let mut log = Log::new(LogFormat::DataFlashBin);
            for n in names {
                let t = MsgTable {
                    name: n.to_string(),
                    base: n.to_string(),
                    time: vec![1.0, 5.0, 2.5],
                    ..Default::default()
                };
                log.messages.insert(n.to_string(), t);
            }
            log.sort_tables();
            assert!(log.messages.values().all(|t| t.time == [1.0, 2.5, 5.0]));
            log.warnings
        };
        assert!(warnings(&["FMT", "FMTU"]).is_empty());
        assert_eq!(warnings(&["FMT", "ATT"]), ["Rows with out-of-order timestamps were sorted: ATT (back 2.5 s)"]);
        let many = warnings(&["A", "B", "C", "D", "E", "F", "G"]);
        assert!(many[0].ends_with("E (back 2.5 s) and 2 more"), "{many:?}");
    }

    #[test]
    fn leap_seconds_by_date() {
        assert_eq!(gps_leap(1_766_000_000.0), 18.0);
        assert_eq!(gps_leap(1_483_228_800.0 + 18.0), 18.0);
        assert_eq!(gps_leap(1_483_228_800.0 + 17.0), 17.0);
        assert_eq!(gps_leap(1_450_000_000.0), 17.0);
        assert_eq!(gps_leap(1_200_000_000.0), 14.0);
    }

    #[test]
    fn num_format() {
        assert_eq!(fmt_num(3.0), "3");
        assert_eq!(fmt_num(3.25), "3.25");
        assert_eq!(fmt_num(-1e-7), "-1.0000e-7");
        assert_eq!(fmt_num(f64::NAN), "NaN");
    }

    fn table(name: &str, fields: &[(&str, Vec<f64>)], time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: fields.iter().map(|(n, _)| FieldMeta { name: n.to_string(), ..Default::default() }).collect(),
            columns: fields.iter().map(|(_, v)| Column::Num(v.clone())).collect(),
            time,
        }
    }

    #[test]
    fn home_follows_the_log() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        // Type 0 is the EKF origin, not home; a 0,0 row is a placeholder.
        log.messages.insert(
            "ORGN".into(),
            table(
                "ORGN",
                &[
                    ("Type", vec![0.0, 1.0, 1.0, 1.0]),
                    ("Lat", vec![9.0, 0.0, 35.0, 36.0]),
                    ("Lng", vec![9.0, 0.0, -106.0, -107.0]),
                ],
                vec![1.0, 2.0, 10.0, 50.0],
            ),
        );
        assert_eq!(log.home_at(5.0), Some((35.0, -106.0)), "before any home: the first one");
        assert_eq!(log.home_at(10.0), Some((35.0, -106.0)));
        assert_eq!(log.home_at(49.0), Some((35.0, -106.0)));
        assert_eq!(log.home_at(60.0), Some((36.0, -107.0)), "a home set again replaces it");

        // MAVLink's HOME_POSITION is in 1e-7 degrees.
        let mut tlog = Log::new(LogFormat::Tlog);
        tlog.messages.insert(
            "HOME_POSITION".into(),
            table(
                "HOME_POSITION",
                &[("latitude", vec![350_000_000.0]), ("longitude", vec![-1_060_000_000.0])],
                vec![3.0],
            ),
        );
        assert_eq!(tlog.home_at(0.0), Some((35.0, -106.0)));
        assert_eq!(Log::new(LogFormat::Tlog).home_at(0.0), None);
    }

    #[test]
    fn plans_from_dataflash_rows() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        // A mission without CTot or Frame columns: those read as missing, not a panic.
        log.messages.insert(
            "CMD".into(),
            table(
                "CMD",
                &[
                    ("CNum", vec![0.0, 1.0]),
                    ("CId", vec![16.0, 16.0]),
                    ("Prm1", vec![0.0, 2.0]),
                    ("Lat", vec![35.0, 35.1]),
                    ("Lng", vec![-106.0, -106.1]),
                    ("Alt", vec![0.0, 30.0]),
                ],
                vec![1.0, 1.0],
            ),
        );
        // Fence types: 98 an inclusion polygon vertex, 93 an exclusion circle, 7 unknown.
        log.messages.insert(
            "FNCE".into(),
            table(
                "FNCE",
                &[
                    ("Seq", vec![0.0, 1.0, 2.0]),
                    ("Type", vec![98.0, 93.0, 7.0]),
                    ("Lat", vec![35.0, 35.2, 0.0]),
                    ("Lng", vec![-106.0, -106.2, 0.0]),
                    ("Count", vec![3.0, 0.0, 0.0]),
                    ("Radius", vec![0.0, 50.0, 0.0]),
                ],
                vec![2.0, 2.0, 2.0],
            ),
        );
        log.messages.insert(
            "RALY".into(),
            table(
                "RALY",
                &[("Seq", vec![0.0]), ("Lat", vec![35.3]), ("Lng", vec![-106.3]), ("Alt", vec![40.0])],
                vec![3.0],
            ),
        );
        log.derive_from_dataflash_tables();
        let mission = &log.plans.get(PlanKind::Mission)[0];
        let wp = &mission.items[1];
        assert_eq!(
            (wp.seq, wp.cmd, wp.params[0], wp.lat, wp.lon, wp.alt, wp.frame),
            (1, 16, 2.0, 35.1, -106.1, 30.0, 0)
        );
        let fence = &log.plans.get(PlanKind::Fence)[0];
        assert_eq!(fence.items.len(), 2, "the unknown fence type is left out");
        assert_eq!((fence.items[0].cmd, fence.items[0].params[0]), (mission::cmd::FENCE_POLYGON_INCLUSION, 3.0));
        assert_eq!((fence.items[1].cmd, fence.items[1].params[0]), (mission::cmd::FENCE_CIRCLE_EXCLUSION, 50.0));
        let rally = &log.plans.get(PlanKind::Rally)[0].items[0];
        assert_eq!((rally.lat, rally.alt, rally.frame), (35.3, 40.0, 3), "no flags: above home");
    }

    #[test]
    fn out_of_order_rows_nan_times_and_an_empty_arm_table() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert("EV".into(), table("EV", &[("Id", vec![11.0, 10.0])], vec![20.0, 5.0]));
        log.messages.insert("ARM".into(), table("ARM", &[("ArmState", vec![])], vec![]));
        log.messages.insert("ATT".into(), table("ATT", &[("Roll", vec![1.0, 2.0, 3.0])], vec![1.0, 30.0, f64::NAN]));
        // Columns shorter than the times: padded, not a panic.
        log.messages.insert("PARM".into(), {
            let mut t = table("PARM", &[("Value", vec![5.0])], vec![2.0, 3.0]);
            t.fields.push(FieldMeta { name: "Name".into(), ..Default::default() });
            t.columns.push(Column::Str(vec!["X".into()]));
            t
        });
        log.params.insert(
            "WP_SPEED".into(),
            Param { name: "WP_SPEED".into(), value: 2.0, default: None, history: vec![(9.0, 3.0), (1.0, 2.0)] },
        );
        log.mission_seq = vec![(10.0, 2), (3.0, 1)];
        log.derive_from_dataflash_tables();
        log.finalize();
        // EV's arm events survive the empty ARM table, in time order.
        let kinds: Vec<_> = log.events.iter().map(|e| (e.time, e.kind)).collect();
        assert_eq!(kinds, [(5.0, EventKind::Arm), (20.0, EventKind::Disarm)]);
        assert_eq!((log.t_min, log.t_max), (1.0, 30.0));
        let p = &log.params["WP_SPEED"];
        assert_eq!((p.value, p.value_at(5.0)), (3.0, Some(2.0)));
        assert_eq!(log.param_changes.len(), 1);
        assert_eq!((log.mission_seq_at(5.0), log.mission_seq_at(12.0)), (Some(1), Some(2)));
        assert_eq!(log.mission_seq_at(f64::NAN), None);
        assert_eq!(log.messages["PARM"].columns[0].display(1), "NaN");
        assert_eq!(log.messages["ATT"].index_at(f64::NAN), None);
        assert_eq!(log.messages["ATT"].index_at(1e9), Some(1), "a NaN time is never at or before t");
        assert!(at_or_before(-0.0, 0.0) && at_or_before(0.0, -0.0) && !at_or_before(f64::NAN, 1.0));
        // A negative NaN sorts last too, not before every number as `total_cmp` has it.
        assert!(!at_or_before(-f64::NAN, 1.0) && !at_or_before(-f64::NAN, f64::NEG_INFINITY));
        let mut t = MsgTable { time: vec![-f64::NAN, 2.0, 1.0], ..Default::default() };
        assert!(!t.is_time_sorted());
        t.sort_by_time();
        assert_eq!(&t.time[..2], &[1.0, 2.0]);
        assert_eq!(t.index_at(1.5), Some(0));
    }

    #[test]
    fn out_of_order_param_rows_make_no_change_to_the_same_value() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        // In file order 2, 3, 3; in time order 2 (t1), 3 (t5), 3 (t9): one change, not two.
        let history = vec![(1.0, 2.0), (9.0, 3.0), (5.0, 3.0)];
        log.params.insert("WP_SPEED".into(), Param { name: "WP_SPEED".into(), value: 3.0, default: None, history });
        log.finalize();
        assert_eq!(log.params["WP_SPEED"].history, [(1.0, 2.0), (5.0, 3.0)]);
        let ch: Vec<_> = log.param_changes.iter().map(|c| (c.time, c.old, c.new)).collect();
        assert_eq!(ch, [(5.0, 2.0, 3.0)]);
    }

    #[test]
    fn param_changes_in_time_order() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        let mut add = |name: &str, history: Vec<(f64, f64)>| {
            let value = history.last().unwrap().1;
            log.params.insert(name.into(), Param { name: name.into(), value, default: None, history });
        };
        add("WP_SPEED", vec![(1.0, 2.0), (50.0, 3.0), (90.0, 2.5)]);
        add("STAT_RUNTIME", vec![(1.0, 100.0), (60.0, 160.0)]);
        add("ATC_RAT_RLL_P", vec![(1.0, 0.1)]);
        log.finalize();
        let c: Vec<_> =
            log.param_changes.iter().map(|c| (c.time, c.name.as_str(), c.old, c.new, c.automatic)).collect();
        assert_eq!(
            c,
            [
                (50.0, "WP_SPEED", 2.0, 3.0, false),
                (60.0, "STAT_RUNTIME", 100.0, 160.0, true),
                (90.0, "WP_SPEED", 3.0, 2.5, false)
            ]
        );
        let p = &log.params["WP_SPEED"];
        assert_eq!(
            (p.value_at(0.5), p.value_at(50.0), p.value_at(70.0), p.value_at(1e9)),
            (None, Some(3.0), Some(3.0), Some(2.5))
        );
        for n in ["BARO1_GND_PRESS", "BARO_GND_PRESS", "ARSPD2_OFFSET", "MIS_TOTAL", "FENCE_TOTAL", "STAT_FLTTIME"] {
            assert!(is_automatic_param(n), "{n}");
        }
        for n in ["SERVO1_TRIM", "MIS_RESTART", "FENCE_ENABLE", "ARSPD_USE", "BARO_ALT_OFFSET"] {
            assert!(!is_automatic_param(n), "{n}");
        }
        assert!(!log.is_automatic_param("COMPASS_DEC"));
        log.params.insert(
            "COMPASS_AUTODEC".into(),
            Param { name: "COMPASS_AUTODEC".into(), value: 1.0, default: None, history: vec![] },
        );
        assert!(log.is_automatic_param("COMPASS_DEC"));
    }
}
