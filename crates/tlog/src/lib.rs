//! MAVLink telemetry log (.tlog) parser.
//!
//! A tlog is a sequence of `[u64 big-endian unix time in µs][MAVLink v1/v2 frame]`.
//! Messages are decoded generically from the bundled ArduPilot XML definitions,
//! straight into columnar tables.

use logcore::{
    Column, Event, EventKind, FieldMeta, Log, LogFormat, MissionItem, MissionRow, ModeChange, MsgTable, Param,
    PlanKind, TextMsg, VehicleType,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

mod matlab;
mod slice;
pub use matlab::{tlog_to_mat_to, TlogMatReport};
pub use slice::{slice, SliceReport};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a tlog: {0}")]
    Format(String),
}

/// Bundled fallback definitions (ArduPilot/mavlink commit [`BUNDLED_VERSION`]). These XML
/// files are LGPL-3 (see `mavlink/README.md`); the `bundled-definitions` feature (on by
/// default) embeds them. Without it, load definitions at runtime with [`Dialect::from_dir`].
#[cfg(feature = "bundled-definitions")]
const BUNDLED: &[(&str, &str)] = &[
    ("ardupilotmega.xml", include_str!("../mavlink/ardupilotmega.xml")),
    ("common.xml", include_str!("../mavlink/common.xml")),
    ("standard.xml", include_str!("../mavlink/standard.xml")),
    ("minimal.xml", include_str!("../mavlink/minimal.xml")),
    ("uAvionix.xml", include_str!("../mavlink/uAvionix.xml")),
    ("icarous.xml", include_str!("../mavlink/icarous.xml")),
    ("loweheiser.xml", include_str!("../mavlink/loweheiser.xml")),
    ("cubepilot.xml", include_str!("../mavlink/cubepilot.xml")),
    ("csAirLink.xml", include_str!("../mavlink/csAirLink.xml")),
];
/// ArduPilot/mavlink commit the bundled XML was taken from.
#[cfg(feature = "bundled-definitions")]
pub const BUNDLED_VERSION: &str = "ed44169bcecef9e31156789516c56624015c3443";
/// Top-level dialect file; its `<include>`s are followed recursively.
pub const TOP_DIALECT: &str = "ardupilotmega.xml";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ty {
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    U64,
    I64,
    F32,
    F64,
    Char,
}

impl Ty {
    /// Whether an f32 holds every value of this type exactly.
    fn f32_exact(self) -> bool {
        matches!(self, Ty::U8 | Ty::I8 | Ty::U16 | Ty::I16 | Ty::F32)
    }

    fn parse(s: &str) -> Option<Ty> {
        Some(match s {
            "uint8_t" | "uint8_t_mavlink_version" => Ty::U8,
            "int8_t" => Ty::I8,
            "uint16_t" => Ty::U16,
            "int16_t" => Ty::I16,
            "uint32_t" => Ty::U32,
            "int32_t" => Ty::I32,
            "uint64_t" => Ty::U64,
            "int64_t" => Ty::I64,
            "float" => Ty::F32,
            "double" => Ty::F64,
            "char" => Ty::Char,
            _ => return None,
        })
    }
    fn size(self) -> usize {
        match self {
            Ty::U8 | Ty::I8 | Ty::Char => 1,
            Ty::U16 | Ty::I16 => 2,
            Ty::U32 | Ty::I32 | Ty::F32 => 4,
            Ty::U64 | Ty::I64 | Ty::F64 => 8,
        }
    }
    fn c_name(self) -> &'static str {
        match self {
            Ty::U8 => "uint8_t",
            Ty::I8 => "int8_t",
            Ty::U16 => "uint16_t",
            Ty::I16 => "int16_t",
            Ty::U32 => "uint32_t",
            Ty::I32 => "int32_t",
            Ty::U64 => "uint64_t",
            Ty::I64 => "int64_t",
            Ty::F32 => "float",
            Ty::F64 => "double",
            Ty::Char => "char",
        }
    }
    fn read(self, b: &[u8]) -> f64 {
        match self {
            Ty::U8 | Ty::Char => b[0] as f64,
            Ty::I8 => b[0] as i8 as f64,
            Ty::U16 => u16::from_le_bytes([b[0], b[1]]) as f64,
            Ty::I16 => i16::from_le_bytes([b[0], b[1]]) as f64,
            Ty::U32 => u32::from_le_bytes(b[..4].try_into().unwrap()) as f64,
            Ty::I32 => i32::from_le_bytes(b[..4].try_into().unwrap()) as f64,
            Ty::U64 => u64::from_le_bytes(b[..8].try_into().unwrap()) as f64,
            Ty::I64 => i64::from_le_bytes(b[..8].try_into().unwrap()) as f64,
            Ty::F32 => f32::from_le_bytes(b[..4].try_into().unwrap()) as f64,
            Ty::F64 => f64::from_le_bytes(b[..8].try_into().unwrap()),
        }
    }
}

#[derive(Debug, Clone)]
struct FieldDef {
    name: String,
    ty: Ty,
    array: usize,
    unit: Option<String>,
    offset: usize,
    /// Name of the `<enum>` whose values this field holds.
    enum_name: Option<String>,
    description: String,
}

#[derive(Debug, Clone)]
struct MsgDef {
    name: String,
    description: String,
    /// Fields in wire order.
    fields: Vec<FieldDef>,
    /// Full (untruncated) payload length.
    len: usize,
    crc_extra: u8,
}

fn x25(crc: u16, b: u8) -> u16 {
    let mut tmp = b ^ (crc as u8);
    tmp ^= tmp << 4;
    (crc >> 8) ^ ((tmp as u16) << 8) ^ ((tmp as u16) << 3) ^ ((tmp as u16) >> 4)
}

fn crc(bytes: &[u8], init: u16) -> u16 {
    bytes.iter().fold(init, |c, &b| x25(c, b))
}

/// A set of MAVLink message definitions, loaded from XML at runtime.
#[derive(Debug, Clone)]
pub struct Dialect {
    defs: HashMap<u32, MsgDef>,
    /// `<enum>` definitions by name, merged over all files.
    enums: HashMap<String, Arc<logcore::EnumTable>>,
    /// What each `MAV_CMD`'s parameters 1 to 7 hold, merged over all files.
    command_params: HashMap<u32, [CommandParam; 7]>,
    /// Files that were loaded, in include order.
    pub files: Vec<String>,
}

/// One of a `MAV_CMD`'s seven parameters, as the definitions describe it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommandParam {
    /// `Hold`; empty for a parameter without a label, most of which the command doesn't use.
    pub label: String,
    pub units: Option<String>,
    /// The `<enum>` whose values it holds ([`Dialect::enum_table`]).
    pub enum_name: Option<String>,
    pub description: String,
}

#[derive(Debug, thiserror::Error)]
pub enum DialectError {
    #[error("{file}: {msg}")]
    Xml { file: String, msg: String },
    #[error("missing include file {0}")]
    Missing(String),
    #[error("dialect does not define HEARTBEAT")]
    NoHeartbeat,
}

/// A name that stays inside its directory: no separators, drive letters or dot names.
pub fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
}

impl Dialect {
    /// The definitions compiled into the binary.
    #[cfg(feature = "bundled-definitions")]
    pub fn bundled() -> &'static Dialect {
        static D: std::sync::OnceLock<Dialect> = std::sync::OnceLock::new();
        D.get_or_init(|| {
            Dialect::load(TOP_DIALECT, |f| BUNDLED.iter().find(|(n, _)| *n == f).map(|(_, x)| x.to_string()))
                .expect("bundled MAVLink XML is valid")
        })
    }

    /// Load `ardupilotmega.xml` (and its includes) from a directory.
    pub fn from_dir(dir: &Path) -> Result<Dialect, DialectError> {
        Dialect::load(TOP_DIALECT, |f| std::fs::read_to_string(dir.join(f)).ok())
    }

    /// Load `top` and follow `<include>` recursively, reading files with `read`.
    pub fn load(top: &str, read: impl Fn(&str) -> Option<String>) -> Result<Dialect, DialectError> {
        let mut d =
            Dialect { defs: HashMap::new(), enums: HashMap::new(), command_params: HashMap::new(), files: Vec::new() };
        let mut raw_enums: HashMap<String, (bool, Vec<logcore::EnumValue>)> = HashMap::new();
        // In order of reference (breadth first): a file's definitions win over those of
        // the files it includes.
        let mut queue = std::collections::VecDeque::from([top.to_string()]);
        while let Some(file) = queue.pop_front() {
            if d.files.contains(&file) {
                continue;
            }
            let xml = read(&file).ok_or_else(|| DialectError::Missing(file.clone()))?;
            let doc = roxmltree::Document::parse(&xml)
                .map_err(|e| DialectError::Xml { file: file.clone(), msg: e.to_string() })?;
            for inc in doc.descendants().filter(|n| n.has_tag_name("include")) {
                if let Some(t) = inc.text() {
                    let name = t.trim();
                    // Includes name files beside the including one: a path (absolute, or
                    // with ".." or separators) could reach files outside the folder.
                    if !is_plain_file_name(name) {
                        return Err(DialectError::Xml {
                            file: file.clone(),
                            msg: format!("include \"{name}\" is not a plain file name"),
                        });
                    }
                    queue.push_back(name.to_string());
                }
            }
            d.add_messages(&doc);
            add_enums(&doc, &mut raw_enums);
            add_command_params(&doc, &mut d.command_params);
            d.files.push(file);
        }
        if !d.defs.contains_key(&0) {
            return Err(DialectError::NoHeartbeat);
        }
        d.enums = raw_enums
            .into_iter()
            .map(|(name, (bitmask, values))| {
                let t = logcore::EnumTable::new(name.clone(), bitmask, values);
                (name, Arc::new(t))
            })
            .collect();
        Ok(d)
    }

    /// Names of the include files referenced by an XML document (plain file names only).
    pub fn includes_of(xml: &str) -> Vec<String> {
        roxmltree::Document::parse(xml)
            .map(|doc| {
                doc.descendants()
                    .filter(|n| n.has_tag_name("include"))
                    .filter_map(|n| n.text())
                    .map(|t| t.trim().to_string())
                    .filter(|t| is_plain_file_name(t))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A message's id, by name (`ATTITUDE` → 30).
    pub fn message_id(&self, name: &str) -> Option<u32> {
        self.defs.iter().find(|(_, d)| d.name == name).map(|(id, _)| *id)
    }

    /// A message's name, by id.
    pub fn message_name(&self, id: u32) -> Option<&str> {
        self.defs.get(&id).map(|d| d.name.as_str())
    }

    /// An `<enum>` by name (`MAV_CMD`), merged over every file of the dialect.
    pub fn enum_table(&self, name: &str) -> Option<&Arc<logcore::EnumTable>> {
        self.enums.get(name)
    }

    /// What the parameters of `MAV_CMD` number `cmd` hold (param 1 first).
    pub fn command_params(&self, cmd: u32) -> Option<&[CommandParam; 7]> {
        self.command_params.get(&cmd)
    }

    pub fn message_count(&self) -> usize {
        self.defs.len()
    }

    fn add_messages(&mut self, doc: &roxmltree::Document) {
        let defs = &mut self.defs;
        for m in doc.descendants().filter(|n| n.has_tag_name("message")) {
            let (Some(id), Some(name)) = (m.attribute("id").and_then(|s| s.parse::<u32>().ok()), m.attribute("name"))
            else {
                continue;
            };
            let mut base = Vec::new();
            let mut ext = Vec::new();
            let mut in_ext = false;
            let mut valid = true;
            for c in m.children().filter(|c| c.is_element()) {
                if c.has_tag_name("extensions") {
                    in_ext = true;
                } else if c.has_tag_name("field") {
                    let ty_s = c.attribute("type").unwrap_or("");
                    let (ty_name, array) = match ty_s.split_once('[') {
                        // A payload is at most 255 bytes, so is an array.
                        Some((t, n)) => match n.trim_end_matches(']').parse::<usize>() {
                            Ok(n @ 1..=255) => (t, n),
                            _ => {
                                valid = false;
                                break;
                            }
                        },
                        None => (ty_s, 1),
                    };
                    // A field of an unknown type has an unknown size: every later offset and
                    // the CRC extra would be wrong, so the message can't be decoded at all.
                    let Some(ty) = Ty::parse(ty_name) else {
                        valid = false;
                        break;
                    };
                    let f = FieldDef {
                        name: c.attribute("name").unwrap_or("").to_string(),
                        ty,
                        array,
                        unit: c.attribute("units").map(str::to_string),
                        offset: 0,
                        enum_name: c.attribute("enum").map(str::to_string),
                        description: c
                            .text()
                            .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
                            .unwrap_or_default(),
                    };
                    if in_ext {
                        ext.push(f)
                    } else {
                        base.push(f)
                    }
                }
            }
            if !valid {
                continue;
            }
            // CRC extra covers only non-extension fields, in wire order.
            base.sort_by_key(|f| std::cmp::Reverse(f.ty.size()));
            let mut c = crc(name.as_bytes(), 0xFFFF);
            c = x25(c, b' ');
            for f in &base {
                c = crc(f.ty.c_name().as_bytes(), c);
                c = x25(c, b' ');
                c = crc(f.name.as_bytes(), c);
                c = x25(c, b' ');
                if f.array > 1 {
                    c = x25(c, f.array as u8);
                }
            }
            let crc_extra = ((c & 0xFF) ^ (c >> 8)) as u8;
            let mut fields: Vec<FieldDef> = base.into_iter().chain(ext).collect();
            let mut off = 0;
            for f in &mut fields {
                f.offset = off;
                off += f.ty.size() * f.array;
            }
            if off > 255 {
                continue; // longer than any MAVLink payload: not a usable definition
            }
            // The top-level dialect is loaded first and wins over its includes.
            let description = m
                .children()
                .find(|c| c.has_tag_name("description"))
                .and_then(|c| c.text())
                .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            defs.entry(id).or_insert(MsgDef { name: name.to_string(), description, fields, len: off, crc_extra });
        }
    }
}

#[derive(Clone)]
enum ColB {
    Num(Vec<f64>),
    /// Values an f32 holds exactly ([`Ty::f32_exact`]).
    F32(Vec<f32>),
    Str(Vec<String>),
    Arr(Vec<f32>, usize),
}

/// Whether a field is kept as one array column, rather than a column per element: an
/// array longer than 16 of a type an f32 holds exactly (every one in the bundled
/// definitions; a custom dialect's other long arrays get a column per element).
fn packed(f: &FieldDef) -> bool {
    f.array > 16 && f.ty.f32_exact()
}

/// How one column is read from a message's payload (its full length, trailing zeros
/// restored): the same for a table decoded as frames arrive and for one decoded from its
/// file when first read.
#[derive(Clone, Copy, Debug)]
enum Spec {
    /// A char array, up to its first NUL.
    Str { off: usize, len: usize },
    /// One number: kept as an f32 when that holds it exactly ([`Ty::f32_exact`]).
    Num { off: usize, ty: Ty },
    /// A long array kept as one column ([`packed`]).
    Arr { off: usize, ty: Ty, n: usize },
}

/// The columns of a message: each one's name and units, and how it is read.
fn specs(def: &MsgDef) -> Vec<(FieldMeta, Spec)> {
    let mut out = Vec::new();
    for f in &def.fields {
        let meta = |n: String| FieldMeta { name: n, unit: f.unit.clone(), mult: None, kind: 'f' };
        if f.ty == Ty::Char {
            out.push((meta(f.name.clone()), Spec::Str { off: f.offset, len: f.array }));
        } else if packed(f) {
            out.push((meta(f.name.clone()), Spec::Arr { off: f.offset, ty: f.ty, n: f.array }));
        } else if f.array == 1 {
            out.push((meta(f.name.clone()), Spec::Num { off: f.offset, ty: f.ty }));
        } else {
            for i in 0..f.array {
                out.push((meta(format!("{}[{i}]", f.name)), Spec::Num { off: f.offset + i * f.ty.size(), ty: f.ty }));
            }
        }
    }
    out
}

/// A char field's text: up to its first NUL.
fn read_str(b: &[u8]) -> String {
    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// Bytes `off..off + len` of a payload MAVLink 2 may have cut short (its trailing zeros
/// dropped): straight from it when they are all there, otherwise copied into `buf` with
/// the missing ones zero.
fn field<'a>(payload: &'a [u8], off: usize, len: usize, buf: &'a mut [u8; 255]) -> &'a [u8] {
    if off + len <= payload.len() {
        return &payload[off..off + len];
    }
    let have = payload.len().saturating_sub(off).min(len);
    buf[..len].fill(0);
    if have > 0 {
        buf[..have].copy_from_slice(&payload[off..off + have]);
    }
    &buf[..len]
}

#[derive(Clone)]
struct TableB {
    names: Vec<FieldMeta>,
    specs: Arc<[Spec]>,
    /// The values, decoded as frames arrive; empty for a table read from a file, whose
    /// `frames` are decoded when first read instead.
    cols: Vec<ColB>,
    /// Where each row's frame starts in the file (its first byte, 0xFD or 0xFE).
    frames: Option<logcore::offsets::Offsets>,
    time: Vec<f64>,
}

impl TableB {
    /// Remove the first `k` rows, and return them as a table of their own.
    fn take_front(&mut self, k: usize) -> TableB {
        let cols = self
            .cols
            .iter_mut()
            .map(|c| match c {
                ColB::Num(v) => ColB::Num(v.drain(..k).collect()),
                ColB::F32(v) => ColB::F32(v.drain(..k).collect()),
                ColB::Str(v) => ColB::Str(v.drain(..k).collect()),
                ColB::Arr(v, n) => ColB::Arr(v.drain(..k * *n).collect(), *n),
            })
            .collect();
        TableB {
            names: self.names.clone(),
            specs: self.specs.clone(),
            cols,
            frames: None,
            time: self.time.drain(..k).collect(),
        }
    }

    /// A table with the same columns and no rows.
    fn empty_like(&self) -> TableB {
        let cols = self
            .cols
            .iter()
            .map(|c| match c {
                ColB::Num(_) => ColB::Num(Vec::new()),
                ColB::F32(_) => ColB::F32(Vec::new()),
                ColB::Str(_) => ColB::Str(Vec::new()),
                ColB::Arr(_, n) => ColB::Arr(Vec::new(), *n),
            })
            .collect();
        TableB { names: self.names.clone(), specs: self.specs.clone(), cols, frames: None, time: Vec::new() }
    }

    /// Add `other`'s rows (the same columns) after these.
    fn append(&mut self, other: TableB) {
        self.time.extend(other.time);
        for (c, o) in self.cols.iter_mut().zip(other.cols) {
            match (c, o) {
                (ColB::Num(a), ColB::Num(b)) => a.extend(b),
                (ColB::F32(a), ColB::F32(b)) => a.extend(b),
                (ColB::Str(a), ColB::Str(b)) => a.extend(b),
                (ColB::Arr(a, _), ColB::Arr(b, _)) => a.extend(b),
                _ => {}
            }
        }
    }

    /// A table decoded as frames arrive.
    fn new(def: &MsgDef) -> Self {
        let (names, specs): (Vec<_>, Vec<_>) = specs(def).into_iter().unzip();
        let cols = specs
            .iter()
            .map(|s| match *s {
                Spec::Str { .. } => ColB::Str(Vec::new()),
                Spec::Num { ty, .. } if ty.f32_exact() => ColB::F32(Vec::new()),
                Spec::Num { .. } => ColB::Num(Vec::new()),
                Spec::Arr { n, .. } => ColB::Arr(Vec::new(), n),
            })
            .collect();
        TableB { names, specs: specs.into(), cols, frames: None, time: Vec::new() }
    }

    /// A table of a file's frames, decoded when first read.
    fn of_frames(def: &MsgDef) -> Self {
        let (names, specs): (Vec<_>, Vec<_>) = specs(def).into_iter().unzip();
        let frames = Some(logcore::offsets::Offsets::Packed { lo: Vec::new(), starts: Vec::new() });
        TableB { names, specs: specs.into(), cols: Vec::new(), frames, time: Vec::new() }
    }

    /// Add a row: `payload` its full length (trailing zeros restored).
    fn push(&mut self, payload: &[u8], t: f64) {
        for (c, s) in self.cols.iter_mut().zip(self.specs.iter()) {
            match (c, *s) {
                (ColB::Str(v), Spec::Str { off, len }) => v.push(read_str(&payload[off..off + len])),
                (ColB::Num(v), Spec::Num { off, ty }) => v.push(ty.read(&payload[off..])),
                (ColB::F32(v), Spec::Num { off, ty }) => v.push(ty.read(&payload[off..]) as f32),
                (ColB::Arr(v, _), Spec::Arr { off, ty, n }) => {
                    v.extend((0..n).map(|k| ty.read(&payload[off + k * ty.size()..]) as f32))
                }
                _ => {}
            }
        }
        self.time.push(t);
    }

    /// The first row of numeric column `field`, decoding a file's frame if need be.
    fn first(&self, field: &str, data: Option<&[u8]>) -> Option<f64> {
        let i = self.names.iter().position(|f| f.name == field)?;
        if let (Some(frames), Some(data)) = (&self.frames, data) {
            let Spec::Num { off, ty } = self.specs[i] else { return None };
            let mut buf = [0u8; 255];
            return (!frames.is_empty()).then(|| ty.read(field_of(data, frames.get(0), off, ty.size(), &mut buf)));
        }
        match &self.cols[i] {
            ColB::Num(v) => v.first().copied(),
            ColB::F32(v) => v.first().map(|&x| x as f64),
            _ => None,
        }
    }
}

/// The payload of the frame starting at `pos` in `data` (as sent: MAVLink 2 may have cut
/// its trailing zeros). Bounds-checked: a file's bytes read as zeros (its drive gone) give
/// an empty payload rather than a panic.
fn payload_at(data: &[u8], pos: usize) -> &[u8] {
    let hlen = if data.get(pos) == Some(&0xFD) { 10 } else { 6 };
    let plen = data.get(pos + 1).copied().unwrap_or(0) as usize;
    let start = (pos + hlen).min(data.len());
    &data[start..(start + plen).min(data.len())]
}

/// Bytes `off..off + len` of the payload of the frame at `pos` (see [`field`]).
fn field_of<'a>(data: &'a [u8], pos: usize, off: usize, len: usize, buf: &'a mut [u8; 255]) -> &'a [u8] {
    field(payload_at(data, pos), off, len, buf)
}

/// Tables from this many rows up are decoded on every core.
const PAR_ROWS: usize = 100_000;

/// A table of a tlog file's frames, its columns decoded from the file when first read.
struct FrameSource {
    data: logcore::Bytes,
    specs: Arc<[Spec]>,
    frames: logcore::offsets::Offsets,
}

impl logcore::ColumnSource for FrameSource {
    fn decode(&self, col: usize) -> Column {
        use rayon::prelude::*;
        let data: &[u8] = (*self.data).as_ref();
        let frames = &self.frames;
        let rows = frames.len();
        fn collect<T: Send>(rows: usize, f: impl Fn(usize) -> T + Sync + Send) -> Vec<T> {
            if rows >= PAR_ROWS {
                (0..rows).into_par_iter().map(f).collect()
            } else {
                (0..rows).map(f).collect()
            }
        }
        match self.specs[col] {
            Spec::Str { off, len } => Column::Str(collect(rows, |i| {
                let mut buf = [0u8; 255];
                read_str(field_of(data, frames.get(i), off, len, &mut buf))
            })),
            Spec::Num { off, ty } => {
                let read = move |i: usize| {
                    let mut buf = [0u8; 255];
                    ty.read(field_of(data, frames.get(i), off, ty.size(), &mut buf))
                };
                if ty.f32_exact() {
                    Column::F32(collect(rows, |i| read(i) as f32))
                } else {
                    Column::Num(collect(rows, read))
                }
            }
            Spec::Arr { off, ty, n } => {
                let mut out = vec![0f32; rows * n];
                let fill = |(i, row): (usize, &mut [f32])| {
                    let mut buf = [0u8; 255];
                    let b = field_of(data, frames.get(i), off, n * ty.size(), &mut buf);
                    for (k, x) in row.iter_mut().enumerate() {
                        *x = ty.read(&b[k * ty.size()..]) as f32;
                    }
                };
                if rows >= PAR_ROWS {
                    out.par_chunks_exact_mut(n).enumerate().for_each(fill);
                } else {
                    out.chunks_exact_mut(n).enumerate().for_each(fill);
                }
                Column::Array { data: out, width: n }
            }
        }
    }

    fn take(&self, idx: &[usize]) -> Arc<dyn logcore::ColumnSource> {
        Arc::new(FrameSource { data: self.data.clone(), specs: self.specs.clone(), frames: self.frames.take(idx) })
    }
}

/// Parse a tlog file, read into memory. Its columns are decoded when first read (see
/// [`parse_bytes`]); a reader that maps large files (as Strake does) calls `parse_bytes`.
pub fn parse_file(path: &Path, dialect: &Dialect) -> Result<Log, Error> {
    let data = std::fs::read(path)?;
    let size = data.len() as u64;
    let mut log = parse_bytes(Arc::new(data), dialect)?;
    log.path = Some(path.to_path_buf());
    log.file_size = size;
    Ok(log)
}

/// Parse a tlog file's bytes, which the log keeps: opening finds each frame and its time,
/// and a field's values are decoded from the frames the first time something reads them
/// ([`Column::Lazy`]), so a large log opens quickly and holds little besides its bytes
/// (which, mapped, stay in the system's file cache).
pub fn parse_bytes(data: logcore::Bytes, dialect: &Dialect) -> Result<Log, Error> {
    parse_bytes_with(data, dialect, |_| {}, || {})
}

/// [`parse_bytes`], calling `reached` with how far into the file it has come (in bytes)
/// now and then, for a progress bar, and `again` if it starts over from the beginning (a
/// large file is gone through in parallel pieces; when those can't be joined, it is gone
/// through again in one).
pub fn parse_bytes_with(
    data: logcore::Bytes,
    dialect: &Dialect,
    mut reached: impl FnMut(usize),
    again: impl FnOnce(),
) -> Result<Log, Error> {
    let bytes: &[u8] = (*data).as_ref();
    if bytes.is_empty() {
        return Err(Error::Format("empty file".into()));
    }
    let defs = &dialect.defs;
    let tried = bytes.len() >= PAR_WALK_MIN && rayon::current_num_threads() > 1;
    let parallel = if tried {
        let done = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            // The walk's end (or panic) drops `tx`, which ends the wait at once.
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let h = s.spawn(|| {
                let _tx = tx;
                walk_parallel(bytes, defs, &done)
            });
            while rx.recv_timeout(std::time::Duration::from_millis(30))
                == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                reached(done.load(std::sync::atomic::Ordering::Relaxed));
            }
            h.join().unwrap_or(None)
        })
    } else {
        None
    };
    let dec = match parallel {
        Some(d) => d,
        None => {
            if tried {
                again();
            }
            let mut dec = Decoder::new();
            walk(bytes, defs, |f| match f {
                Found::Frame(Scan::Frame { msgid, sys, comp, .. }, pos, ts) => {
                    dec.add_frame(&defs[&msgid], (msgid, sys, comp), pos, ts);
                    // (every 16 MiB or so)
                    if dec.frames.is_multiple_of(1 << 19) {
                        reached(pos);
                    }
                }
                Found::Frame(..) => {}
                Found::Unknown(msgid, ..) => *dec.unknown.entry(msgid).or_default() += 1,
                Found::BadCrc => dec.bad_crc += 1,
            });
            dec
        }
    };
    build(dec, dialect, Some(&data)).map(|(log, _)| log)
}

/// How many of the first frames' timestamps [`start_stamp`] looks at.
const START_STAMPS: usize = 64;

/// The log's start (Unix microseconds): the first timestamp within a minute of the median
/// of the first frames'. Every time is measured from it, so one corrupt timestamp on the
/// first frame must not shift the whole log (and lose its wall clock).
fn start_stamp(stamps: &[i64]) -> i64 {
    let mut sorted = stamps.to_vec();
    sorted.sort_unstable();
    let Some(&median) = sorted.get(sorted.len() / 2) else { return 0 };
    stamps.iter().copied().find(|&ts| ts.abs_diff(median) <= 60_000_000).unwrap_or(median)
}

/// What [`scan`] found at a position.
#[derive(Debug, PartialEq)]
enum Scan {
    /// A frame whose CRC checks: header length, payload length, message id, system,
    /// component, and its whole length (header, payload, CRC, signature).
    Frame { hlen: usize, plen: usize, msgid: u32, sys: u8, comp: u8, total: usize },
    /// A frame of a message the definitions don't have (its CRC can't be checked).
    Unknown { msgid: u32, total: usize },
    /// A frame whose CRC is wrong.
    BadCrc,
    /// The data ends inside what may be a frame.
    Short,
    /// No frame starts here.
    NoFrame,
}

/// Look for a MAVLink v1 or v2 frame starting at `data[pos]`.
fn scan(data: &[u8], pos: usize, defs: &HashMap<u32, MsgDef>) -> Scan {
    let n = data.len();
    let (hlen, plen, msgid, sys, comp, sig) = match data.get(pos) {
        Some(0xFD) if pos + 10 <= n => {
            let plen = data[pos + 1] as usize;
            let id = data[pos + 7] as u32 | (data[pos + 8] as u32) << 8 | (data[pos + 9] as u32) << 16;
            let flags = data[pos + 2];
            if flags & !1 != 0 {
                // Incompatibility flags other than "signed": a frame we can't read (or a
                // false start).
                return Scan::NoFrame;
            }
            let sig = if flags & 1 != 0 { 13 } else { 0 };
            (10, plen, id, data[pos + 5], data[pos + 6], sig)
        }
        Some(0xFE) if pos + 6 <= n => {
            (6, data[pos + 1] as usize, data[pos + 5] as u32, data[pos + 3], data[pos + 4], 0)
        }
        Some(0xFD | 0xFE) => return Scan::Short,
        _ => return Scan::NoFrame,
    };
    let total = hlen + plen + 2 + sig;
    if pos + total > n {
        return Scan::Short;
    }
    let Some(def) = defs.get(&msgid) else { return Scan::Unknown { msgid, total } };
    let frame = &data[pos + 1..pos + hlen + plen];
    let c = x25(crc(frame, 0xFFFF), def.crc_extra);
    let got = u16::from_le_bytes([data[pos + hlen + plen], data[pos + hlen + plen + 1]]);
    if c != got {
        return Scan::BadCrc;
    }
    Scan::Frame { hlen, plen, msgid, sys, comp, total }
}

/// Tables by (message id, system, component). Looked up once a frame, so with a quick hash
/// rather than the standard one (which resists collisions crafted against it, which a few
/// dozen keys from a log need no protection from).
type Tables = HashMap<(u32, u8, u8), TableB, std::hash::BuildHasherDefault<KeyHasher>>;

/// A multiply-rotate hash of a table key's few integers.
#[derive(Default)]
struct KeyHasher(u64);

impl std::hash::Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u64(b as u64));
    }
    fn write_u8(&mut self, x: u8) {
        self.write_u64(x as u64);
    }
    fn write_u32(&mut self, x: u32) {
        self.write_u64(x as u64);
    }
    fn write_u64(&mut self, x: u64) {
        self.0 = (self.0.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

/// MAVLink frames decoded into a table per (message, system, component), from a file or a
/// live stream: [`Decoder::log`] makes a [`Log`] of what it holds so far.
#[derive(Default, Clone)]
pub struct Decoder {
    tables: Tables,
    /// The first timestamps of good frames, to choose the start from (`start_stamp`).
    stamps: Vec<i64>,
    bad_crc: usize,
    /// Unknown message ids, with their frame counts.
    unknown: std::collections::BTreeMap<u32, usize>,
    /// A stream's bytes not yet decoded: the start of a frame split across reads.
    tail: Vec<u8>,
    /// Frames decoded so far.
    frames: u64,
    payload: Vec<u8>,
    /// Decoding a live stream (`push_bytes`): times start at the first frame received, and
    /// the vehicle, once found, stays the vehicle (`log`), so names and times of what is
    /// already plotted don't change as more arrives.
    live: bool,
    primary: Option<(u8, u8)>,
    /// A live stream's last frames, to drop exact copies (`push_bytes`).
    recent: std::collections::VecDeque<(i64, Vec<u8>)>,
    duplicates: u64,
    /// Rows trimmed from the tables that a log's parameters, messages and missions are
    /// read from ([`HELD`]): kept for those, not plotted.
    held: Tables,
    /// The latest trim (Unix µs): rows before it are only for what `held` gives.
    cut: Option<f64>,
    /// Messages handed on (`push_bytes`'s `frame`) but not kept in the tables ([`Decoder::pass`]).
    passed: Vec<u32>,
}

/// Messages whose rows outlive a rolling window or Clear, for what they say rather than
/// as series: parameters (PARAM_VALUE), text (STATUSTEXT, which also names the firmware)
/// and mission, fence and rally items (MISSION_COUNT, MISSION_ITEM, MISSION_ITEM_INT).
/// All are sent rarely, so few rows.
const HELD: [u32; 5] = [22, 253, 44, 39, 73];

/// The component whose PARAM_VALUEs, with the vehicle's system id, are a ground station's
/// note of the vehicle's parameters, fetched as a file (MAV_COMP_ID_MISSIONPLANNER). MAVProxy
/// records them so: as the vehicle's own, they would upset its sequence numbers.
pub const FETCHED_BY: u8 = 190;

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Hand frames of message `msgid` on without keeping them in the tables: for messages
    /// something else takes care of (a log being downloaded arrives as FILE_TRANSFER_PROTOCOL).
    pub fn pass(&mut self, msgid: u32) {
        if !self.passed.contains(&msgid) {
            self.passed.push(msgid);
        }
    }

    /// Frames of a live stream dropped as exact copies of one just received.
    pub fn duplicates(&self) -> u64 {
        self.duplicates
    }

    /// Whether a live frame repeats one of the last few byte for byte, sequence number
    /// included, within 50 ms: the same telemetry arriving twice, as when MAVProxy has two
    /// outputs to the same port. A sender's next frame has the next sequence number, so a
    /// real one doesn't match (nor, from a sender that doesn't count, a later one).
    fn repeated(&mut self, f: &[u8], ts: i64) -> bool {
        const KEPT: usize = 64;
        if self.recent.iter().any(|(t, r)| ts.abs_diff(*t) <= 50_000 && r == f) {
            self.duplicates += 1;
            return true;
        }
        if self.recent.len() == KEPT {
            self.recent.pop_front();
        }
        self.recent.push_back((ts, f.to_vec()));
        false
    }

    /// Frames decoded so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Frames with a bad CRC so far.
    pub fn bad_crc(&self) -> usize {
        self.bad_crc
    }

    /// Add a frame's payload (as sent: MAVLink 2 may have cut its trailing zeros), received
    /// at `ts` (Unix µs).
    fn add(&mut self, def: &MsgDef, payload: &[u8], key: (u32, u8, u8), ts: i64) {
        if self.stamps.len() < START_STAMPS {
            self.stamps.push(ts);
        }
        // MAVLink 2 truncates trailing zero bytes: restore the full payload.
        if self.payload.len() < def.len {
            self.payload.resize(def.len.max(255), 0);
        }
        let k = payload.len().min(def.len);
        self.payload[..k].copy_from_slice(&payload[..k]);
        self.payload[k..def.len].fill(0);
        // Microseconds for now: seconds from the start once it is chosen.
        self.tables.entry(key).or_insert_with(|| TableB::new(def)).push(&self.payload[..def.len], ts as f64);
        self.frames += 1;
    }

    /// Add the frames `later` found further on in the same file ([`walk_parallel`]).
    fn append(&mut self, later: Decoder) {
        for ts in later.stamps {
            if self.stamps.len() < START_STAMPS {
                self.stamps.push(ts);
            }
        }
        for (key, t) in later.tables {
            match self.tables.get_mut(&key) {
                Some(mine) => {
                    if let (Some(a), Some(b)) = (&mut mine.frames, &t.frames) {
                        for o in b.iter() {
                            a.push_ascending(o);
                        }
                    }
                    mine.time.extend(t.time);
                }
                None => {
                    self.tables.insert(key, t);
                }
            }
        }
        for (id, k) in later.unknown {
            *self.unknown.entry(id).or_default() += k;
        }
        self.bad_crc += later.bad_crc;
        self.frames += later.frames;
    }

    /// Add the frame starting at `pos` in a file, received at `ts` (Unix µs), to be decoded
    /// when its table's columns are first read.
    fn add_frame(&mut self, def: &MsgDef, key: (u32, u8, u8), pos: usize, ts: i64) {
        if self.stamps.len() < START_STAMPS {
            self.stamps.push(ts);
        }
        let t = self.tables.entry(key).or_insert_with(|| TableB::of_frames(def));
        if let Some(f) = &mut t.frames {
            f.push_ascending(pos);
        }
        t.time.push(ts as f64);
        self.frames += 1;
    }

    /// Decode bytes received from a live link at `ts` (Unix µs), as they come: a frame
    /// split across reads is finished by the next. Calls `frame` with every frame's bytes
    /// (known message or not), to record them.
    pub fn push_bytes(&mut self, bytes: &[u8], ts: i64, dialect: &Dialect, mut frame: impl FnMut(&[u8])) {
        self.live = true;
        let mut data = std::mem::take(&mut self.tail);
        data.extend_from_slice(bytes);
        let mut pos = 0;
        while pos < data.len() {
            match scan(&data, pos, &dialect.defs) {
                Scan::Frame { total, .. } if self.repeated(&data[pos..pos + total], ts) => pos += total,
                Scan::Frame { hlen, plen, msgid, sys, comp, total } => {
                    if !self.passed.contains(&msgid) {
                        self.add(&dialect.defs[&msgid], &data[pos + hlen..pos + hlen + plen], (msgid, sys, comp), ts);
                    }
                    frame(&data[pos..pos + total]);
                    pos += total;
                }
                // Its CRC can't be checked: taken as a frame only if another starts right
                // after it (or the read ends there, as a datagram does), so a stray sync
                // byte on a noisy link doesn't swallow the good frames after it.
                Scan::Unknown { msgid, total } if matches!(data.get(pos + total), None | Some(0xFD | 0xFE)) => {
                    if self.repeated(&data[pos..pos + total], ts) {
                        pos += total;
                        continue;
                    }
                    *self.unknown.entry(msgid).or_default() += 1;
                    frame(&data[pos..pos + total]);
                    pos += total;
                }
                Scan::Unknown { .. } => pos += 1,
                Scan::BadCrc => {
                    self.bad_crc += 1;
                    pos += 1;
                }
                Scan::Short => break,
                Scan::NoFrame => pos += 1,
            }
        }
        // Keep a possible frame's start for the next read; never more than one frame.
        let keep = &data[pos.min(data.len())..];
        self.tail = keep[keep.len().saturating_sub(MAX_FRAME)..].to_vec();
    }

    /// Add a whole frame to a live stream from elsewhere than the link ([`FETCHED_BY`]): not
    /// counted, and a frame the link has sent part of isn't disturbed.
    pub fn push_frame(&mut self, frame: &[u8], ts: i64, dialect: &Dialect) {
        if let Scan::Frame { hlen, plen, msgid, sys, comp, .. } = scan(frame, 0, &dialect.defs) {
            self.add(&dialect.defs[&msgid], &frame[hlen..hlen + plen], (msgid, sys, comp), ts);
            self.frames -= 1;
        }
    }

    /// A [`Log`] of every frame so far (copied: decoding can go on).
    pub fn log(&mut self, dialect: &Dialect) -> Result<Log, Error> {
        // What `build` reads, without the stream's scratch (partial frame, recent frames).
        let copy = Decoder {
            tables: self.tables.clone(),
            stamps: self.stamps.clone(),
            bad_crc: self.bad_crc,
            unknown: self.unknown.clone(),
            live: self.live,
            primary: self.primary,
            held: self.held.clone(),
            cut: self.cut,
            ..Default::default()
        };
        let (log, primary) = build(copy, dialect, None)?;
        if self.live && self.primary.is_none() {
            self.primary = primary;
        }
        Ok(log)
    }

    /// Drop every row received before `ts` (Unix µs), for a live stream's rolling window
    /// (and Clear, with `ts` now). Times stay measured from the session's start, and the
    /// vehicle found stays the vehicle; a table left empty goes. Rows are in receive order,
    /// so each table loses a run from its front.
    pub fn trim_before(&mut self, ts: i64) {
        let cut = ts as f64;
        let held = &mut self.held;
        let mut any = false;
        self.tables.retain(|key, t| {
            let k = t.time.partition_point(|&x| x < cut);
            if k > 0 {
                any = true;
                let front = t.take_front(k);
                if HELD.contains(&key.0) {
                    held.entry(*key).or_insert_with(|| front.empty_like()).append(front);
                }
            }
            !t.time.is_empty()
        });
        // (only once something went: until then the start is the session's)
        if any {
            self.cut = Some(self.cut.map_or(cut, |c| c.max(cut)));
        }
    }

    /// Forget a partial frame (the stream was cut, and the next bytes start afresh).
    pub fn drop_partial(&mut self) {
        self.tail.clear();
    }

    /// The vehicle (system, component), once a live stream's [`Decoder::log`] has found it
    /// by its HEARTBEAT.
    pub fn primary(&self) -> Option<(u8, u8)> {
        self.primary
    }
}

/// A MAVLink 2 frame (unsigned) of message `msgid` from `sys`/`comp`, with `payload`
/// laid out in wire order (shorter is padded with zeros; trailing zeros are cut, as
/// MAVLink 2 does). None for a message the definitions don't have.
pub fn encode(dialect: &Dialect, msgid: u32, sys: u8, comp: u8, seq: u8, payload: &[u8]) -> Option<Vec<u8>> {
    let def = dialect.defs.get(&msgid)?;
    let mut p = payload[..payload.len().min(def.len)].to_vec();
    p.resize(def.len, 0);
    while p.len() > 1 && p.last() == Some(&0) {
        p.pop();
    }
    let mut f = vec![0xFD, p.len() as u8, 0, 0, seq, sys, comp, msgid as u8, (msgid >> 8) as u8, (msgid >> 16) as u8];
    f.extend(&p);
    let c = x25(crc(&f[1..], 0xFFFF), def.crc_extra);
    f.extend(c.to_le_bytes());
    Some(f)
}

/// A COMMAND_LONG frame (MAVLink 2) from `sys`/`comp` to `target` (system, component):
/// `command` with its seven parameters, no confirmation.
#[allow(clippy::too_many_arguments)]
pub fn command_long(
    dialect: &Dialect,
    sys: u8,
    comp: u8,
    seq: u8,
    target: (u8, u8),
    command: u16,
    params: [f32; 7],
) -> Option<Vec<u8>> {
    let mut p = Vec::with_capacity(33);
    for v in params {
        p.extend(v.to_le_bytes());
    }
    p.extend(command.to_le_bytes());
    p.extend([target.0, target.1, 0]);
    encode(dialect, 76, sys, comp, seq, &p)
}

/// A whole frame's message id, system, component and payload (as sent: MAVLink 2 may
/// have cut trailing zeros). None if it isn't a frame.
pub fn frame_parts(frame: &[u8]) -> Option<(u32, u8, u8, &[u8])> {
    match *frame.first()? {
        0xFD if frame.len() >= 12 => {
            let plen = frame[1] as usize;
            let id = frame[7] as u32 | (frame[8] as u32) << 8 | (frame[9] as u32) << 16;
            Some((id, frame[5], frame[6], frame.get(10..10 + plen)?))
        }
        0xFE if frame.len() >= 8 => {
            let plen = frame[1] as usize;
            Some((frame[5] as u32, frame[3], frame[4], frame.get(6..6 + plen)?))
        }
        _ => None,
    }
}

/// The longest MAVLink frame: a v2 header, 255 bytes of payload, CRC and signature.
const MAX_FRAME: usize = 10 + 255 + 2 + 13;

/// What [`walk`] finds in a tlog file.
enum Found<'a> {
    /// A good frame of a known message: its scan, and the position of its first byte.
    Frame(Scan, usize, i64),
    /// An in-step frame of an unknown message, its bytes and timestamp.
    Unknown(u32, &'a [u8], i64),
    /// An in-step frame with a bad CRC.
    BadCrc,
}

/// Go through a tlog file's frames (each after its 8-byte timestamp).
fn walk<'a>(data: &'a [u8], defs: &HashMap<u32, MsgDef>, on: impl FnMut(Found<'a>)) {
    walk_range(data, defs, 8, data.len(), on);
}

/// [`walk`] from `start` (a frame's first byte, as if the frame before ended there) to
/// `end`; returns where it stopped, and whether it was in step there.
fn walk_range<'a>(
    data: &'a [u8],
    defs: &HashMap<u32, MsgDef>,
    start: usize,
    end: usize,
    mut on: impl FnMut(Found<'a>),
) -> (usize, bool) {
    // Where the next frame starts if the file is in step: right after the last good frame
    // and the next timestamp. Elsewhere the parser is resyncing, byte by byte, and a 0xFD
    // or 0xFE byte (often inside a timestamp) is only a false start, not worth reporting.
    // Some tlogs (ArduPilot's autotest) hold timestamped non-MAVLink text, which needs
    // such resyncing.
    let mut expected = start;
    let mut pos = start;
    let n = data.len();
    while pos < end && pos + 8 <= n {
        let in_step = pos == expected;
        // timestamp precedes the frame
        let ts = || u64::from_be_bytes(data[pos - 8..pos].try_into().unwrap()) as i64;
        match scan(data, pos, defs) {
            f @ Scan::Frame { total, .. } => {
                on(Found::Frame(f, pos, ts()));
                pos += total + 8;
                expected = pos;
            }
            Scan::Unknown { msgid, total } if in_step => {
                // Most likely a real frame of a message we have no definition for: skip it.
                on(Found::Unknown(msgid, &data[pos..pos + total], ts()));
                pos += total + 8;
                expected = pos;
            }
            Scan::BadCrc => {
                if in_step {
                    on(Found::BadCrc);
                }
                pos += 1;
            }
            // Could be a false sync byte near the end, or no frame: keep scanning.
            Scan::Unknown { .. } | Scan::Short | Scan::NoFrame => pos += 1,
        }
    }
    (pos, pos == expected)
}

/// Files this size and up are walked on every core ([`walk_parallel`]).
const PAR_WALK_MIN: usize = 16 << 20;

/// The first frame at or after `from` that starts a run of three good frames in step:
/// a place a walk can start from as if it had come from the start of the file. A false
/// frame (random bytes passing a CRC) is about one in 65536; three in step, none.
fn anchor(data: &[u8], defs: &HashMap<u32, MsgDef>, from: usize, limit: usize) -> Option<usize> {
    let n = data.len();
    let good = |p: usize| match scan(data, p, defs) {
        Scan::Frame { total, .. } => Some(p + total + 8),
        _ => None,
    };
    (from.max(8)..limit.min(n)).find(|&p| {
        matches!(data[p], 0xFD | 0xFE) && good(p).and_then(|q| good(q).filter(|&q| q + 8 <= n)).and_then(good).is_some()
    })
}

/// [`walk`]'s frames, found on every core: the file is cut into stretches, each starting
/// at an [`anchor`], walked at once, and joined in order. Each stretch must end in step
/// exactly where the next starts, which makes the join the same as one walk from the
/// start; if one doesn't (data no anchor could make sense of), None, to walk it in one
/// go instead. `done` counts the bytes walked, for progress.
fn walk_parallel(data: &[u8], defs: &HashMap<u32, MsgDef>, done: &std::sync::atomic::AtomicUsize) -> Option<Decoder> {
    use rayon::prelude::*;
    use std::sync::atomic::Ordering;
    let n = data.len();
    let parts = rayon::current_num_threads().min(n / (4 << 20)).max(1);
    let step = n / parts;
    let mut starts = vec![8];
    for k in 1..parts {
        if let Some(a) = anchor(data, defs, k * step, (k + 1) * step) {
            if a > *starts.last().unwrap() {
                starts.push(a);
            }
        }
    }
    let ends: Vec<usize> = starts[1..].iter().copied().chain([n]).collect();
    let decs: Vec<Option<Decoder>> = starts
        .par_iter()
        .zip(ends.par_iter())
        .map(|(&a, &b)| {
            let mut dec = Decoder::new();
            let mut last = a;
            let (stop, in_step) = walk_range(data, defs, a, b, |f| match f {
                Found::Frame(Scan::Frame { msgid, sys, comp, .. }, pos, ts) => {
                    dec.add_frame(&defs[&msgid], (msgid, sys, comp), pos, ts);
                    if pos - last >= 1 << 22 {
                        done.fetch_add(pos - last, Ordering::Relaxed);
                        last = pos;
                    }
                }
                Found::Frame(..) => {}
                Found::Unknown(msgid, ..) => *dec.unknown.entry(msgid).or_default() += 1,
                Found::BadCrc => dec.bad_crc += 1,
            });
            done.fetch_add(b.saturating_sub(last), Ordering::Relaxed);
            // The next stretch starts where this one ends, in step (the last runs to the end).
            (b == n || (stop == b && in_step)).then_some(dec)
        })
        .collect();
    let mut decs: Vec<Decoder> = decs.into_iter().collect::<Option<_>>()?;
    // Each table's rows in all, so the joined tables grow once, not by doubling.
    let mut rows: HashMap<(u32, u8, u8), usize> = HashMap::new();
    for d in &decs[1..] {
        for (k, t) in &d.tables {
            *rows.entry(*k).or_default() += t.time.len();
        }
    }
    let mut out = decs.remove(0);
    for (k, t) in out.tables.iter_mut() {
        let more = rows.get(k).copied().unwrap_or(0);
        t.time.reserve_exact(more);
        if let Some(f) = &mut t.frames {
            f.reserve(more);
        }
    }
    for d in decs {
        out.append(d);
    }
    Some(out)
}

/// Parse an in-memory tlog.
pub fn parse(data: &[u8], dialect: &Dialect) -> Result<Log, Error> {
    let defs = &dialect.defs;
    let mut dec = Decoder::new();
    walk(data, defs, |f| match f {
        Found::Frame(Scan::Frame { hlen, plen, msgid, sys, comp, .. }, pos, ts) => {
            dec.add(&defs[&msgid], &data[pos + hlen..pos + hlen + plen], (msgid, sys, comp), ts)
        }
        Found::Frame(..) => {}
        Found::Unknown(msgid, ..) => *dec.unknown.entry(msgid).or_default() += 1,
        Found::BadCrc => dec.bad_crc += 1,
    });
    build(dec, dialect, None).map(|(log, _)| log)
}

/// A tlog file's frames as they were received: each one's timestamp (Unix µs) and bytes,
/// frames of unknown messages included. To send a recorded session again (`replay`).
pub fn frames<'a>(data: &'a [u8], dialect: &Dialect) -> Vec<(i64, &'a [u8])> {
    let mut out = Vec::new();
    walk(data, &dialect.defs, |f| match f {
        Found::Frame(Scan::Frame { total, .. }, pos, ts) => out.push((ts, &data[pos..pos + total])),
        Found::Unknown(_, bytes, ts) => out.push((ts, bytes)),
        _ => {}
    });
    out
}

/// The log of a decoder's frames, and the vehicle chosen. `data`: the file a decoder of
/// a file's frames ([`Decoder::add_frame`]) found them in.
fn build(dec: Decoder, dialect: &Dialect, data: Option<&logcore::Bytes>) -> Result<(Log, Option<(u8, u8)>), Error> {
    let Decoder { mut tables, stamps, bad_crc, unknown, live, primary: kept, held, cut, .. } = dec;
    if tables.is_empty() && held.is_empty() {
        return Err(Error::Format("no valid MAVLink frames".into()));
    }
    // Rows trimmed but held go back in front, for what is read from them, and come out of
    // the tables again before the time range is found.
    for (key, h) in held {
        let rest = tables.remove(&key);
        let mut t = h;
        if let Some(r) = rest {
            t.append(r);
        }
        tables.insert(key, t);
    }
    let defs = &dialect.defs;
    // A live stream's times are this computer's receive times: the first is the start,
    // fixed (a median of the first frames would move as they arrive).
    let t0 = if live { stamps.first().copied().unwrap_or(0) } else { start_stamp(&stamps) };
    for tb in tables.values_mut() {
        tb.time.iter_mut().for_each(|t| *t = (*t - t0 as f64) * 1e-6);
    }

    // The vehicle is the system/component sending autopilot heartbeats: an ArduPilot one
    // first, then any other autopilot, then the most heartbeats, then the lowest ids (so
    // the choice doesn't depend on hash order). Ground stations, companion computers,
    // gimbals, cameras and the like are not vehicles.
    let hb_id = 0;
    let bytes: Option<&[u8]> = data.map(|d| (**d).as_ref());
    let first = |t: &TableB, field: &str| t.first(field, bytes);
    let primary = kept.or_else(|| {
        tables
            .iter()
            .filter(|((id, _, _), t)| *id == hb_id && !t.time.is_empty())
            .filter_map(|((_, s, c), t)| {
                let autopilot = first(t, "autopilot")?;
                let ty = first(t, "type").unwrap_or(f64::NAN);
                // MAV_AUTOPILOT_GENERIC (0) and _INVALID (8); MAV_TYPE_GCS, ONBOARD_CONTROLLER,
                // GIMBAL, ADSB, CAMERA, CHARGING_STATION, FLARM, SERVO, ODID, ...
                const NOT_VEHICLES: [f64; 13] =
                    [6.0, 18.0, 26.0, 27.0, 30.0, 31.0, 32.0, 33.0, 34.0, 36.0, 37.0, 38.0, 39.0];
                if autopilot == 0.0 || autopilot == 8.0 || NOT_VEHICLES.contains(&ty) {
                    return None;
                }
                Some(((autopilot == 3.0, t.time.len(), std::cmp::Reverse((*s, *c))), (*s, *c)))
            })
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, sc)| sc)
    });

    // Without an identified vehicle, a message type sent by several sources keeps them apart.
    let mut sources: HashMap<u32, usize> = HashMap::new();
    for (id, _, _) in tables.keys() {
        *sources.entry(*id).or_default() += 1;
    }
    let mut log = Log::new(LogFormat::Tlog);
    // tlog timestamps are Unix microseconds; ignore obviously relative timestamps.
    log.utc_offset = Some(t0).filter(|&us| us > 1_000_000_000_000_000).map(|us| us as f64 * 1e-6);
    log.utc_start = log.utc_offset.map(|o| o.floor() as i64);
    for ((id, s, c), tb) in tables {
        let def = &defs[&id];
        let plain = match primary {
            Some(p) => p == (s, c),
            None => sources[&id] == 1,
        };
        let name = if plain { def.name.clone() } else { format!("{}[{s}:{c}]", def.name) };
        let columns = match (tb.frames, data) {
            (Some(frames), Some(data)) => {
                let rows = frames.len();
                let source: Arc<dyn logcore::ColumnSource> =
                    Arc::new(FrameSource { data: data.clone(), specs: tb.specs.clone(), frames });
                (0..tb.specs.len())
                    .map(|i| Column::lazy(source.clone(), i, rows, matches!(tb.specs[i], Spec::Num { .. })))
                    .collect()
            }
            _ => tb
                .cols
                .into_iter()
                .map(|c| match c {
                    ColB::Num(v) => Column::Num(v),
                    ColB::F32(v) => Column::F32(v),
                    ColB::Str(v) => Column::Str(v),
                    ColB::Arr(v, w) => Column::Array { data: v, width: w },
                })
                .collect(),
        };
        log.messages.insert(
            name.clone(),
            MsgTable { name, base: def.name.clone(), instance: None, fields: tb.names, columns, time: tb.time },
        );
    }
    if bad_crc > 0 {
        log.warnings.push(format!("{bad_crc} frames with bad CRC skipped"));
    }
    if !unknown.is_empty() {
        let n: usize = unknown.values().sum();
        let ids: Vec<String> = unknown.keys().map(|id| id.to_string()).collect();
        log.warnings.push(format!(
            "{n} frame{} with unknown message ids skipped (ids {}): MAVLink definitions may be missing",
            if n == 1 { "" } else { "s" },
            ids.join(", ")
        ));
    }
    // Names for enum-valued fields, by message base name.
    let present: std::collections::HashSet<&str> = log.messages.values().map(|t| t.base.as_str()).collect();
    for def in defs.values().filter(|d| present.contains(d.name.as_str())) {
        if !def.description.is_empty() {
            log.docs.insert((def.name.clone(), String::new()), def.description.clone());
        }
        for f in def.fields.iter().filter(|f| !f.description.is_empty()) {
            log.docs.insert((def.name.clone(), f.name.clone()), f.description.clone());
        }
        for f in def.fields.iter().filter(|f| f.array == 1) {
            if let Some(t) = f.enum_name.as_ref().and_then(|n| dialect.enums.get(n)) {
                log.enums.insert((def.name.clone(), f.name.clone()), t.clone());
            }
        }
    }
    log.sort_tables();
    derive(&mut log, cut.is_some(), primary);
    if let Some(cut) = cut {
        let cut = (cut - t0 as f64) * 1e-6;
        log.messages.retain(|_, t| {
            let k = t.time.partition_point(|&x| x < cut);
            if k > 0 {
                t.time.drain(..k);
                for c in &mut t.columns {
                    match c {
                        Column::Num(v) => drop(v.drain(..k)),
                        Column::F32(v) => drop(v.drain(..k)),
                        Column::Str(v) => drop(v.drain(..k)),
                        Column::Array { data, width } => drop(data.drain(..k * *width)),
                        // MAVLink tables are decoded as they are read.
                        Column::Lazy(_) => *c = c.take(&(k..c.len()).collect::<Vec<_>>()),
                    }
                }
            }
            !t.time.is_empty()
        });
        // (docs and names for messages left, as before)
    }
    if log.vehicle != VehicleType::Unknown {
        let modes = logcore::EnumTable::from_pairs(format!("{} flight mode", log.vehicle.label()), log.vehicle.modes());
        log.enums.insert(("HEARTBEAT".into(), "custom_mode".into()), Arc::new(modes));
    }
    log.finalize();
    Ok((log, primary))
}

/// Collect `<enum>` entries, merging an enum spread over several files. Entry names lose
/// the enum's own prefix: `GPS_FIX_TYPE_RTK_FIXED` becomes `RTK_FIXED`.
fn add_enums(doc: &roxmltree::Document, out: &mut HashMap<String, (bool, Vec<logcore::EnumValue>)>) {
    for e in doc.descendants().filter(|n| n.has_tag_name("enum")) {
        let Some(name) = e.attribute("name") else { continue };
        let entry = out.entry(name.to_string()).or_insert((false, Vec::new()));
        entry.0 |= e.attribute("bitmask") == Some("true");
        let prefix = format!("{name}_");
        for x in e.children().filter(|c| c.has_tag_name("entry")) {
            let (Some(v), Some(n)) = (x.attribute("value"), x.attribute("name")) else { continue };
            let Some(value) = logcore::parse_enum_value(v) else { continue };
            let short = n.strip_prefix(&prefix).filter(|s| !s.is_empty()).unwrap_or(n);
            let description = x
                .children()
                .find(|c| c.has_tag_name("description"))
                .and_then(|c| c.text())
                .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            entry.1.push(logcore::EnumValue { value, name: short.to_string(), description });
        }
    }
}

/// The `<param>`s of every `MAV_CMD` entry; a command already in `out` stays as it is.
fn add_command_params(doc: &roxmltree::Document, out: &mut HashMap<u32, [CommandParam; 7]>) {
    let commands = doc.descendants().filter(|n| n.has_tag_name("enum") && n.attribute("name") == Some("MAV_CMD"));
    for x in commands.flat_map(|e| e.children()).filter(|c| c.has_tag_name("entry")) {
        let Some(cmd) = x.attribute("value").and_then(logcore::parse_enum_value).and_then(|v| u32::try_from(v).ok())
        else {
            continue;
        };
        let mut params: [CommandParam; 7] = Default::default();
        for p in x.children().filter(|c| c.has_tag_name("param")) {
            let index = p.attribute("index").and_then(|i| i.parse::<usize>().ok());
            let Some(slot) = index.and_then(|i| params.get_mut(i.checked_sub(1)?)) else { continue };
            *slot = CommandParam {
                label: p.attribute("label").unwrap_or_default().to_string(),
                units: p.attribute("units").map(str::to_string),
                enum_name: p.attribute("enum").map(str::to_string),
                description: p.text().map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default(),
            };
        }
        out.entry(cmd).or_insert(params);
    }
}

/// The parameters, modes, events, text and missions in `log`'s tables. `trimmed`: its
/// first rows are a rolling window's start, not the session's, so a vehicle already armed
/// there is no arming. `vehicle`: its system and component, when found.
fn derive(log: &mut Log, trimmed: bool, vehicle: Option<(u8, u8)>) {
    if let Some(hb) = log.messages.get("HEARTBEAT") {
        if let (Some(ty), Some(cm), Some(bm)) = (hb.num("type"), hb.num("custom_mode"), hb.num("base_mode")) {
            if let Some(&t) = ty.first() {
                log.vehicle = VehicleType::from_mav_type(t as u32);
            }
            let mut last_mode = None;
            let mut last_arm = None;
            for i in 0..cm.len() {
                let m = cm[i] as u32;
                if last_mode != Some(m) {
                    log.modes.push(ModeChange {
                        time: hb.time[i],
                        num: m,
                        name: log.vehicle.mode_name(m),
                        reason: None,
                    });
                    last_mode = Some(m);
                }
                let armed = (bm[i] as u32) & 128 != 0;
                if last_arm.is_some_and(|a| a != armed) || (last_arm.is_none() && armed && !trimmed) {
                    log.events.push(Event {
                        time: hb.time[i],
                        kind: if armed { EventKind::Arm } else { EventKind::Disarm },
                        desc: if armed { "ARMED".into() } else { "DISARMED".into() },
                    });
                }
                last_arm = Some(armed);
            }
        }
    }
    if let Some(st) = log.messages.get("STATUSTEXT") {
        if let (Some(sev), Some(txt)) = (st.num("severity"), st.str("text")) {
            log.text.extend(statustext(&st.time, &sev, txt, st.num("id").as_deref(), st.num("chunk_seq").as_deref()));
        }
    }
    if log.firmware.is_none() {
        let v = log.text.iter().find(|m| VehicleType::from_firmware_string(&m.text) != VehicleType::Unknown);
        log.firmware = v.map(|m| m.text.clone());
    }
    // The vehicle's own, and those a ground station fetched as a file, in the order they came.
    let fetched = vehicle.map(|(s, _)| format!("PARAM_VALUE[{s}:{FETCHED_BY}]"));
    let mut params: Vec<(f64, String, f64)> = Vec::new();
    for pv in ["PARAM_VALUE"].into_iter().chain(fetched.as_deref()).filter_map(|n| log.messages.get(n)) {
        if let (Some(ids), Some(vals)) = (pv.str("param_id"), pv.num("param_value")) {
            params.extend((0..ids.len()).map(|i| (pv.time[i], ids[i].clone(), vals[i])));
        }
    }
    params.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (time, name, value) in params {
        let p =
            log.params.entry(name.clone()).or_insert_with(|| Param { name, value, default: None, history: Vec::new() });
        if p.history.last().map(|h| h.1.to_bits()) != Some(value.to_bits()) {
            p.history.push((time, value));
        }
        p.value = value;
    }
    log.params.sort_keys();
    // Mission, fence and rally items in either direction (a GCS downloading them from the
    // vehicle, or uploading them to it), from every sender.
    let mut rows: [Vec<MissionRow>; 3] = Default::default();
    // List lengths from MISSION_COUNT (sent before the items in an upload or download),
    // per list, from any sender.
    let mut counts: [Vec<(f64, u32)>; 3] = Default::default();
    for t in log.messages.values().filter(|t| t.base == "MISSION_COUNT") {
        if let Some(n) = t.num("count") {
            let ty = t.num("mission_type");
            for i in 0..n.len() {
                if let Some(kind) = PlanKind::from_mav(ty.as_ref().map_or(0.0, |c| c[i]) as u32) {
                    counts[kind as usize].push((t.time[i], n[i] as u32));
                }
            }
        }
    }
    counts.iter_mut().for_each(|c| c.sort_by(|a, b| a.0.total_cmp(&b.0)));
    // The transfer an item belongs to: the count announced shortly before it (a transfer
    // takes seconds, not minutes), as its time and the length it gave.
    let transfer_at = |kind: PlanKind, t: f64| {
        let c = &counts[kind as usize];
        let i = c.partition_point(|x| logcore::at_or_before(x.0, t)).checked_sub(1)?;
        (t - c[i].0 <= 30.0).then_some(c[i])
    };
    for t in log.messages.values() {
        let (scaled, scale) = match t.base.as_str() {
            "MISSION_ITEM_INT" => (true, 1e-7),
            "MISSION_ITEM" => (false, 1.0),
            _ => continue,
        };
        let g = |f: &str| t.num(f);
        let (Some(seq), Some(cmd), Some(x), Some(y), Some(z)) = (g("seq"), g("command"), g("x"), g("y"), g("z")) else {
            continue;
        };
        // Columns found once, not per row: each is copied whole to widen it.
        let [ty, frame, p1, p2, p3, p4] = ["mission_type", "frame", "param1", "param2", "param3", "param4"].map(g);
        for i in 0..seq.len() {
            let at = |c: &Option<Cow<'_, [f64]>>| c.as_ref().map_or(0.0, |c| c[i]);
            let Some(kind) = PlanKind::from_mav(at(&ty) as u32) else { continue };
            let transfer = transfer_at(kind, t.time[i]);
            rows[kind as usize].push(MissionRow {
                time: t.time[i],
                total: transfer.map(|c| c.1),
                transfer: transfer.map(|c| c.0),
                item: MissionItem {
                    seq: seq[i] as u32,
                    cmd: cmd[i] as u32,
                    params: [at(&p1), at(&p2), at(&p3), at(&p4)],
                    lat: x[i] * scale,
                    lon: y[i] * scale,
                    alt: z[i],
                    frame: at(&frame) as u32,
                    scaled,
                },
            });
        }
    }
    for (kind, rows) in PlanKind::ALL.into_iter().zip(rows) {
        log.set_plan(kind, rows);
    }
    // The item being flown, as the vehicle reports it.
    if let Some(mc) = log.messages.get("MISSION_CURRENT") {
        if let Some(seq) = mc.num("seq") {
            let mut last = None;
            for (&t, &s) in mc.time.iter().zip(seq.iter()) {
                if last != Some(s as u32) {
                    log.mission_seq.push((t, s as u32));
                    last = Some(s as u32);
                }
            }
        }
    }
}

/// STATUSTEXT rows as messages, MAVLink 2's chunks joined: a text longer than one message
/// is sent in 50-character pieces sharing a nonzero `id`, numbered by `chunk_seq`, the last
/// one shorter. Each message is timed by its first piece; an unfinished one (the log ended,
/// or a piece was lost) is kept as far as it got.
fn statustext(time: &[f64], sev: &[f64], txt: &[String], id: Option<&[f64]>, seq: Option<&[f64]>) -> Vec<TextMsg> {
    const CHUNK: usize = 50;
    let mut out = Vec::new();
    // id → (index in `out`, next chunk_seq expected)
    let mut open: HashMap<u32, (usize, u32)> = HashMap::new();
    let n = time.len().min(sev.len()).min(txt.len());
    for i in 0..n {
        let severity = Some(sev[i] as u8);
        let msg_id = id.and_then(|c| c.get(i)).copied().filter(|v| v.is_finite() && *v > 0.0).map(|v| v as u32);
        let Some(msg_id) = msg_id else {
            out.push(TextMsg { time: time[i], severity, text: txt[i].clone() });
            continue;
        };
        let chunk = seq.and_then(|c| c.get(i)).copied().filter(|v| v.is_finite()).map_or(0, |v| v as u32);
        // By bytes, as sent: a full piece holding a multi-byte character has fewer chars.
        let complete = txt[i].len() < CHUNK;
        match open.get(&msg_id).copied() {
            Some((k, next)) if chunk == next => {
                out[k].text.push_str(&txt[i]);
                if complete {
                    open.remove(&msg_id);
                } else {
                    open.insert(msg_id, (k, next + 1));
                }
            }
            _ => {
                // A new message (or a piece out of order: shown as its own line).
                out.push(TextMsg { time: time[i], severity, text: txt[i].clone() });
                if complete {
                    open.remove(&msg_id);
                } else {
                    open.insert(msg_id, (out.len() - 1, chunk + 1));
                }
            }
        }
    }
    out
}

#[cfg(all(test, feature = "bundled-definitions"))]
mod tests {
    use super::*;

    #[test]
    fn command_params_are_named() {
        let d = Dialect::bundled();
        let p = d.command_params(178).unwrap(); // DO_CHANGE_SPEED
        assert_eq!((p[0].label.as_str(), p[0].enum_name.as_deref()), ("Speed Type", Some("SPEED_TYPE")));
        assert_eq!((p[1].label.as_str(), p[1].units.as_deref()), ("Speed", Some("m/s")));
        assert!(p[3].label.is_empty(), "unused");
        // ardupilotmega.xml's own, and one from common.xml.
        assert_eq!(d.command_params(42702).unwrap()[1].label, "timeout");
        assert!(d.command_params(16).unwrap()[4].label.starts_with("Latitude"));
        assert!(d.command_params(60000).is_none());
    }

    #[test]
    fn encoded_frames_decode() {
        let d = Dialect::bundled();
        let mut cmd = Vec::new();
        for v in [30.0f32, 20_000.0, 0.0, 0.0, 0.0, 0.0, 0.0] {
            cmd.extend(v.to_le_bytes());
        }
        cmd.extend(511u16.to_le_bytes()); // MAV_CMD_SET_MESSAGE_INTERVAL
        cmd.extend([1, 1, 0]); // target system, component, confirmation
        let f = encode(d, 76, 255, 190, 7, &cmd).unwrap();
        let g = command_long(d, 255, 190, 7, (1, 1), 511, [30.0, 20_000.0, 0.0, 0.0, 0.0, 0.0, 0.0]).unwrap();
        assert_eq!(f, g);
        let (id, sys, comp, payload) = frame_parts(&g).unwrap();
        assert_eq!((id, sys, comp, payload.len()), (76, 255, 190, 32), "the zero confirmation is cut");
        assert_eq!(d.message_id("COMMAND_LONG"), Some(76));
        assert_eq!(d.message_name(30), Some("ATTITUDE"));
        assert_eq!((f[4], f[5], f[6]), (7, 255, 190));
        let mut dec = Decoder::new();
        let mut got = 0;
        dec.push_bytes(&f, 1_700_000_000_000_000, d, |_| got += 1);
        assert_eq!((got, dec.frames(), dec.bad_crc()), (1, 1, 0));
        let log = dec.log(d).unwrap();
        let t = log.messages.values().find(|t| t.base == "COMMAND_LONG").unwrap();
        assert_eq!(t.num("command").as_deref(), Some(&[511.0][..]));
        assert_eq!(t.num("param2").as_deref(), Some(&[20_000.0][..]));
        assert!(encode(d, 9_999_999, 1, 1, 0, &[]).is_none());
    }

    #[test]
    fn crc_extra_matches_known_values() {
        let d = &Dialect::bundled().defs;
        assert_eq!(d[&0].name, "HEARTBEAT");
        assert_eq!(d[&0].crc_extra, 50);
        assert_eq!(d[&30].crc_extra, 39); // ATTITUDE
        assert_eq!(d[&33].crc_extra, 104); // GLOBAL_POSITION_INT
        assert_eq!(d[&253].crc_extra, 83); // STATUSTEXT
    }

    fn frame(id: u32, sys: u8, comp: u8, payload: &[u8], v2: bool, signed: bool, ts_us: u64) -> Vec<u8> {
        let d = &Dialect::bundled().defs[&id];
        let mut f = Vec::new();
        if v2 {
            let mut p = payload.to_vec();
            while p.len() > 1 && *p.last().unwrap() == 0 {
                p.pop(); // MAVLink 2 trailing-zero truncation
            }
            f.extend([
                0xFD,
                p.len() as u8,
                if signed { 1 } else { 0 },
                0,
                0,
                sys,
                comp,
                id as u8,
                (id >> 8) as u8,
                (id >> 16) as u8,
            ]);
            f.extend(&p);
        } else {
            f.extend([0xFE, payload.len() as u8, 0, sys, comp, id as u8]);
            f.extend(payload);
        }
        let c = x25(crc(&f[1..], 0xFFFF), d.crc_extra);
        f.extend(c.to_le_bytes());
        if signed {
            f.extend([0xAA; 13]);
        }
        let mut out = ts_us.to_be_bytes().to_vec();
        out.extend(f);
        out
    }
    fn heartbeat(custom_mode: u32, ty: u8, autopilot: u8, base_mode: u8) -> Vec<u8> {
        let mut p = custom_mode.to_le_bytes().to_vec();
        p.extend([ty, autopilot, base_mode, 0, 0]);
        p
    }

    /// PARAM_VALUE: value, count, index, id (16 chars), type.
    fn param_value(id: &str, v: f32) -> Vec<u8> {
        let mut p = v.to_le_bytes().to_vec();
        p.extend(100u16.to_le_bytes());
        p.extend(0u16.to_le_bytes());
        let mut name = [0u8; 16];
        name[..id.len()].copy_from_slice(id.as_bytes());
        p.extend(name);
        p.push(9); // MAV_PARAM_TYPE_REAL32
        p
    }

    /// STATUSTEXT: severity, text (50 chars).
    fn statustext(sev: u8, text: &str) -> Vec<u8> {
        let mut p = vec![sev];
        let mut t = [0u8; 50];
        t[..text.len()].copy_from_slice(text.as_bytes());
        p.extend(t);
        p
    }

    #[test]
    fn params_text_and_mission_progress_come_from_their_messages() {
        let t0 = 1_700_000_000_000_000u64;
        let at = |s: u64| t0 + s * 1_000_000;
        let mut d = frame(0, 1, 1, &heartbeat(0, 10, 3, 0), true, false, at(0));
        d.extend(frame(253, 1, 1, &statustext(6, "ArduRover V4.6.0 (abcdef12)"), true, false, at(1)));
        d.extend(frame(253, 1, 1, &statustext(2, "PreArm: Bad GPS"), false, false, at(2)));
        // A parameter read twice with one value, then changed: two history entries.
        d.extend(frame(22, 1, 1, &param_value("WP_SPEED", 2.0), true, false, at(3)));
        d.extend(frame(22, 1, 1, &param_value("WP_SPEED", 2.0), true, false, at(4)));
        d.extend(frame(22, 1, 1, &param_value("WP_SPEED", 3.5), true, false, at(5)));
        d.extend(frame(22, 1, 1, &param_value("CRUISE_SPEED", 1.0), true, false, at(5)));
        // MISSION_CURRENT repeats at a steady rate; only the changes are kept.
        for (k, seq) in [1u16, 1, 2, 2, 2, 3].into_iter().enumerate() {
            d.extend(frame(42, 1, 1, &seq.to_le_bytes(), true, false, at(6 + k as u64)));
        }
        let log = parse(&d, Dialect::bundled()).unwrap();

        let text: Vec<_> = log.text.iter().map(|m| (m.severity, m.text.as_str())).collect();
        assert_eq!(text, [(Some(6), "ArduRover V4.6.0 (abcdef12)"), (Some(2), "PreArm: Bad GPS")]);
        assert_eq!(log.firmware.as_deref(), Some("ArduRover V4.6.0 (abcdef12)"), "found in the text");

        let names: Vec<_> = log.params.keys().map(String::as_str).collect();
        assert_eq!(names, ["CRUISE_SPEED", "WP_SPEED"], "sorted by name");
        let wp = &log.params["WP_SPEED"];
        assert_eq!(wp.value, 3.5);
        let hist: Vec<f64> = wp.history.iter().map(|h| h.1).collect();
        assert_eq!(hist, [2.0, 3.5]);
        assert!(wp.history[1].0 > wp.history[0].0);

        let seqs: Vec<u32> = log.mission_seq.iter().map(|m| m.1).collect();
        assert_eq!(seqs, [1, 2, 3]);
        assert_eq!(log.mission_seq_at(log.mission_seq[1].0 + 0.5), Some(2));
    }

    /// Parameters MAVProxy fetched as a file, recorded with the vehicle's system id and its
    /// own component, are the vehicle's; another system's are not. A frame added from
    /// elsewhere leaves one the link has sent part of alone.
    #[test]
    fn parameters_fetched_as_a_file_are_the_vehicles() {
        let t0 = 1_700_000_000_000_000u64;
        let at = |s: u64| t0 + s * 1_000_000;
        let mut d = frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, at(0));
        d.extend(frame(22, 1, FETCHED_BY, &param_value("WP_SPEED", 2.0), true, false, at(1)));
        d.extend(frame(22, 1, FETCHED_BY, &param_value("RTL_ALT", 15.0), true, false, at(1)));
        d.extend(frame(22, 1, 1, &param_value("WP_SPEED", 3.0), true, false, at(2)));
        d.extend(frame(22, 7, FETCHED_BY, &param_value("WP_SPEED", 9.0), true, false, at(3)));
        let log = parse(&d, Dialect::bundled()).unwrap();
        assert_eq!(log.params.keys().collect::<Vec<_>>(), ["RTL_ALT", "WP_SPEED"]);
        let hist: Vec<f64> = log.params["WP_SPEED"].history.iter().map(|h| h.1).collect();
        assert_eq!(hist, [2.0, 3.0], "in the order they came");

        let defs = Dialect::bundled();
        let mut dec = Decoder::new();
        let hb = &frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, 0)[8..];
        dec.push_bytes(&hb[..9], t0 as i64, defs, |_| {});
        dec.push_frame(&frame(22, 1, FETCHED_BY, &param_value("RTL_ALT", 15.0), true, false, 0)[8..], t0 as i64, defs);
        dec.push_bytes(&hb[9..], t0 as i64, defs, |_| {});
        assert_eq!(dec.frames(), 1, "the link's own");
        assert_eq!(dec.log(defs).unwrap().params["RTL_ALT"].value, 15.0);
    }

    #[test]
    fn a_corrupt_first_timestamp_does_not_shift_the_log() {
        let t0 = 1_700_000_000_000_000u64;
        for bad in [0u64, 12_345, t0 + 3_000_000_000_000, u64::MAX] {
            let mut d = frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, bad);
            for k in 1..=20 {
                d.extend(frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, t0 + k * 1_000_000));
            }
            let log = parse(&d, Dialect::bundled()).unwrap();
            let hb = &log.messages["HEARTBEAT"];
            assert_eq!(hb.time.len(), 21);
            // Times run from the first good frame, the wall clock is kept, and the corrupt
            // row stays out of the log's range.
            assert_eq!(log.utc_offset, Some((t0 + 1_000_000) as f64 * 1e-6), "bad {bad}");
            assert!(log.t_min <= 1.0 && log.t_max == 19.0, "bad {bad}: {} to {}", log.t_min, log.t_max);
        }
    }

    #[test]
    fn the_vehicle_is_the_autopilot_not_a_companion_or_gimbal() {
        let t0 = 1_700_000_000_000_000u64;
        let mut d = Vec::new();
        for k in 0..3 {
            let t = t0 + k * 100_000;
            d.extend(frame(0, 1, 191, &heartbeat(0, 18, 3, 0), true, false, t)); // companion
            d.extend(frame(0, 1, 154, &heartbeat(0, 26, 3, 0), true, false, t)); // gimbal
            d.extend(frame(0, 2, 1, &heartbeat(0, 2, 0, 0), true, false, t)); // generic
        }
        d.extend(frame(0, 1, 1, &heartbeat(0, 10, 3, 0), true, false, t0 + 500_000)); // rover
        let log = parse(&d, Dialect::bundled()).unwrap();
        assert!(log.messages.contains_key("HEARTBEAT"));
        assert_eq!(log.messages["HEARTBEAT"].num("type").as_deref().unwrap(), &[10.0]);
        // Two equal autopilots: the lower ids win, every time.
        let mut d = Vec::new();
        d.extend(frame(0, 2, 1, &heartbeat(0, 2, 3, 0), true, false, t0));
        d.extend(frame(0, 1, 1, &heartbeat(0, 10, 3, 0), true, false, t0 + 1));
        for _ in 0..5 {
            let log = parse(&d, Dialect::bundled()).unwrap();
            assert_eq!(log.messages["HEARTBEAT"].num("type").as_deref().unwrap(), &[10.0]);
        }
    }

    #[test]
    fn parses_synthetic_tlog() {
        let t0 = 1_700_000_000_000_000u64;
        let mut d = Vec::new();
        d.extend(frame(0, 255, 190, &heartbeat(0, 6, 8, 0), true, false, t0)); // GCS
        d.extend(frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, t0 + 100_000)); // copter, STABILIZE, disarmed
        let mut att = 1234u32.to_le_bytes().to_vec();
        for v in [0.5f32, -0.25, 1.0, 0.0, 0.0, 0.0] {
            att.extend(v.to_le_bytes());
        }
        d.extend(frame(30, 1, 1, &att, false, false, t0 + 200_000)); // MAVLink 1
        d.extend(frame(0, 1, 1, &heartbeat(5, 2, 3, 128), true, true, t0 + 300_000)); // signed, LOITER, armed
        d.extend(t0.to_be_bytes());
        d.extend([0xFD, 9, 0]); // truncated junk at EOF must not abort or panic
        let log = parse(&d, Dialect::bundled()).unwrap();
        assert_eq!(log.vehicle, VehicleType::Copter);
        let hb = &log.messages["HEARTBEAT"];
        assert_eq!(hb.num("custom_mode").as_deref().unwrap(), &[0.0, 5.0]);
        assert_eq!(hb.num("mavlink_version").as_deref().unwrap(), &[0.0, 0.0]);
        assert!(log.messages.contains_key("HEARTBEAT[255:190]"));
        assert_eq!(log.messages["ATTITUDE"].num("roll").as_deref().unwrap(), &[0.5]);
        assert!((log.messages["ATTITUDE"].time[0] - 0.2).abs() < 1e-9);
        assert_eq!(log.modes.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["STABILIZE", "LOITER"]);
        assert_eq!(log.events.len(), 1);
        assert!(log.warnings.is_empty(), "{:?}", log.warnings);
        // Enum names come from the definitions; flight modes from the vehicle type.
        let e = |m: &str, f: &str| log.enums.get(&(m.to_string(), f.to_string())).cloned();
        assert_eq!(e("HEARTBEAT", "type").unwrap().label(2.0).as_deref(), Some("QUADROTOR"));
        let bm = e("HEARTBEAT", "base_mode").unwrap();
        assert!(bm.bitmask);
        assert_eq!(bm.label(128.0).as_deref(), Some("SAFETY_ARMED"));
        assert_eq!(e("HEARTBEAT", "custom_mode").unwrap().label(5.0).as_deref(), Some("LOITER"));
        assert!(e("GPS_RAW_INT", "fix_type").is_none(), "only messages in the log");
    }

    /// A live stream, split anywhere across reads, decodes to the same log as the file.
    #[test]
    fn a_stream_decodes_as_the_file_does() {
        let t0 = 1_700_000_000_000_000u64;
        let mut att = 1234u32.to_le_bytes().to_vec();
        for v in [0.5f32, -0.25, 1.0, 0.0, 0.0, 0.0] {
            att.extend(v.to_le_bytes());
        }
        let frames = [
            frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, t0),
            frame(30, 1, 1, &att, false, false, t0 + 100_000),
            frame(0, 1, 1, &heartbeat(5, 2, 3, 128), true, true, t0 + 200_000),
            frame(22, 1, 1, &param_value("ATC_RAT_RLL_P", 0.135), true, false, t0 + 300_000),
            frame(253, 1, 1, &statustext(6, "ArduCopter V4.6.2"), true, false, t0 + 400_000),
        ];
        let file: Vec<u8> = frames.concat();
        let want = parse(&file, Dialect::bundled()).unwrap();
        for chunk in [1usize, 3, 7, 64, 4096] {
            let mut dec = Decoder::new();
            let mut recorded = Vec::new();
            for f in &frames {
                let ts = i64::from_be_bytes(f[..8].try_into().unwrap());
                for c in f[8..].chunks(chunk) {
                    dec.push_bytes(c, ts, Dialect::bundled(), |fr| recorded.extend_from_slice(fr));
                }
                // junk between frames is skipped
                dec.push_bytes(&[0x00, 0x13], ts, Dialect::bundled(), |_| {});
            }
            let got = dec.log(Dialect::bundled()).unwrap();
            assert_eq!(dec.frames(), 5);
            let listed = super::frames(&file, Dialect::bundled());
            assert_eq!(listed.len(), 5);
            assert_eq!(listed[1].0, t0 as i64 + 100_000);
            let names = |l: &Log| l.messages.keys().cloned().collect::<Vec<_>>();
            assert_eq!(names(&got), names(&want), "chunk {chunk}");
            for (k, t) in &want.messages {
                assert_eq!(got.messages[k].time, t.time, "{k}, chunk {chunk}");
                for f in &t.fields {
                    assert_eq!(got.messages[k].num(&f.name), t.num(&f.name), "{k}.{}", f.name);
                }
            }
            assert_eq!(got.modes.len(), want.modes.len());
            assert_eq!(got.params.len(), 1);
            assert_eq!(got.firmware, want.firmware);
            // the frames handed out to be recorded are the frames sent
            let sent: Vec<u8> = frames.iter().flat_map(|f| f[8..].to_vec()).collect();
            assert_eq!(recorded, sent, "chunk {chunk}");
            // decoding goes on after a snapshot
            let mut more = dec.clone();
            more.push_bytes(&frames[1][8..], t0 as i64 + 500_000, Dialect::bundled(), |_| {});
            assert_eq!(more.log(Dialect::bundled()).unwrap().messages["ATTITUDE"].len(), 2);
        }
    }

    /// A live stream's vehicle and start stay put as more arrives: what is plotted keeps
    /// its name and times.
    #[test]
    fn a_stream_keeps_its_vehicle_and_start() {
        let d = Dialect::bundled();
        let t0 = 1_700_000_000_000_000i64;
        let mut dec = Decoder::new();
        let push = |dec: &mut Decoder, f: Vec<u8>, ts: i64| dec.push_bytes(&f[8..], ts, d, |_| {});
        let mut att = 0u32.to_le_bytes().to_vec();
        att.extend([0u8; 24]);
        push(&mut dec, frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, 0), t0);
        push(&mut dec, frame(30, 1, 1, &att, true, false, 0), t0 + 1_000);
        let first = dec.log(d).unwrap();
        assert_eq!(dec.primary(), Some((1, 1)));
        assert!(first.messages.contains_key("ATTITUDE"));
        // A second copter, sending more heartbeats, then later frames with odd stamps: the
        // first vehicle stays plain ATTITUDE, and times still start at the first frame.
        for k in 0..5 {
            push(&mut dec, frame(0, 2, 1, &heartbeat(0, 2, 3, 0), true, false, 0), t0 - 50_000_000 + k);
            push(&mut dec, frame(30, 2, 1, &att, true, false, 0), t0 + 2_000 + k);
        }
        let later = dec.log(d).unwrap();
        assert_eq!(later.messages["ATTITUDE"].time, first.messages["ATTITUDE"].time);
        assert!(later.messages.contains_key("ATTITUDE[2:1]"));
    }

    /// A rolling window drops old rows from the front; times keep their start, the
    /// vehicle stays the vehicle, and a table left empty goes.
    #[test]
    fn trimming_keeps_the_start_and_the_vehicle() {
        let d = Dialect::bundled();
        let t0 = 1_700_000_000_000_000i64;
        let mut dec = Decoder::new();
        let push = |dec: &mut Decoder, f: Vec<u8>, ts: i64| dec.push_bytes(&f[8..], ts, d, |_| {});
        let mut att = 0u32.to_le_bytes().to_vec();
        att.extend([0u8; 24]);
        push(&mut dec, frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, 0), t0);
        for k in 0..10i64 {
            push(&mut dec, frame(30, 1, 1, &att, true, false, 0), t0 + k * 1_000_000);
        }
        dec.log(d).unwrap();
        dec.trim_before(t0 + 6_000_000);
        let log = dec.log(d).unwrap();
        assert_eq!(log.messages["ATTITUDE"].time, [6.0, 7.0, 8.0, 9.0]);
        assert!(!log.messages.contains_key("HEARTBEAT"), "an empty table goes");
        assert_eq!(dec.primary(), Some((1, 1)));
        assert!(log.messages["ATTITUDE"].num("roll").is_some_and(|v| v.len() == 4));
        // Clear: nothing is left, and new data still counts from the session's start.
        dec.trim_before(t0 + 20_000_000);
        assert!(dec.log(d).is_err());
        push(&mut dec, frame(30, 1, 1, &att, true, false, 0), t0 + 21_000_000);
        assert_eq!(dec.log(d).unwrap().messages["ATTITUDE"].time, [21.0]);
    }

    /// Parameters outlive the window and Clear; a vehicle armed before the window starts
    /// isn't armed again at its start.
    #[test]
    fn trimming_keeps_parameters_and_arming_honest() {
        let d = Dialect::bundled();
        let t0 = 1_700_000_000_000_000i64;
        let mut dec = Decoder::new();
        let push = |dec: &mut Decoder, f: Vec<u8>, ts: i64| dec.push_bytes(&f[8..], ts, d, |_| {});
        push(&mut dec, frame(22, 1, 1, &param_value("WP_SPEED", 2.0), true, false, 0), t0);
        for k in 0..10i64 {
            // armed (base_mode 128) all along
            push(&mut dec, frame(0, 1, 1, &heartbeat(0, 2, 3, 128), true, false, 0), t0 + k * 1_000_000);
        }
        let all = dec.log(d).unwrap();
        assert_eq!(all.events.iter().filter(|e| e.kind == EventKind::Arm).count(), 1);
        dec.trim_before(t0 + 6_000_000);
        let log = dec.log(d).unwrap();
        assert_eq!(log.params["WP_SPEED"].value, 2.0, "parameters stay");
        assert!(!log.messages.contains_key("PARAM_VALUE"), "but aren't plotted");
        assert_eq!(log.t_min, 6.0, "nor stretch the time range");
        assert!(log.events.iter().all(|e| e.kind != EventKind::Arm), "no arming at the window's start");
        assert_eq!(log.vehicle, VehicleType::Copter);
        dec.trim_before(t0 + 20_000_000);
        assert_eq!(dec.log(d).unwrap().params["WP_SPEED"].value, 2.0, "Clear keeps them too");
    }

    /// The same stream arriving twice (two MAVProxy outputs to one port): each frame is
    /// kept once, and the copies are counted.
    #[test]
    fn a_doubled_stream_is_read_once() {
        let d = Dialect::bundled();
        let mut dec = Decoder::new();
        let mut seen = 0;
        let t0 = 1_700_000_000_000_000i64;
        for k in 0..5u32 {
            let f = frame(0, 1, 1, &heartbeat(k, 2, 3, 0), true, false, 0);
            let t = t0 + k as i64 * 1_000_000;
            dec.push_bytes(&f[8..], t, d, |_| seen += 1);
            dec.push_bytes(&f[8..], t + 300, d, |_| seen += 1);
        }
        assert_eq!((dec.frames(), dec.duplicates(), seen), (5, 5, 5));
        // the same bytes a second later (a sender whose sequence doesn't count) are kept
        let f = frame(0, 1, 1, &heartbeat(4, 2, 3, 0), true, false, 0);
        dec.push_bytes(&f[8..], t0 + 5_000_000, d, |_| seen += 1);
        assert_eq!((dec.frames(), dec.duplicates()), (6, 5));
    }

    /// A stray sync byte that reads as a frame of an unknown message doesn't swallow the
    /// good frame after it.
    #[test]
    fn a_stray_sync_byte_in_a_stream_costs_no_frames() {
        let d = Dialect::bundled();
        let good = frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, 0);
        // 0xFD, length 2, no flags, ids, message 0xEEEEEE (unknown), then the good frame
        // starting within what its length claims.
        let mut bytes = vec![0xFD, 2, 0, 0, 0, 1, 1, 0xEE, 0xEE, 0xEE, 0x11];
        bytes.extend(&good[8..]);
        let mut dec = Decoder::new();
        dec.push_bytes(&bytes, 1_700_000_000_000_000, d, |_| {});
        assert_eq!(dec.frames(), 1);
    }

    /// Timestamped non-MAVLink bytes (ArduPilot's autotest logs console text so) are skipped
    /// without warnings, even when their timestamps hold 0xFD / 0xFE bytes; a real frame of
    /// an unknown message is reported by id.
    #[test]
    fn non_mavlink_records_and_unknown_ids() {
        let t0 = 0x0006_5e9a_9075_fd00u64; // a timestamp holding a 0xFD byte
        let mut d = Vec::new();
        d.extend(frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, t0));
        for (k, b) in b"e0\n".iter().enumerate() {
            d.extend((t0 + 0xFE + k as u64).to_be_bytes());
            d.push(*b);
        }
        d.extend(frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, t0 + 0xFD));
        assert!(parse(&d, Dialect::bundled()).unwrap().warnings.is_empty());
        // An unknown message id, in step with the frames around it.
        let mut f = frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, t0 + 0xFF);
        f[8 + 7..8 + 10].copy_from_slice(&[0x10, 0x27, 0]); // id 10000
        d.extend(f);
        d.extend(frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, t0 + 0x100));
        let log = parse(&d, Dialect::bundled()).unwrap();
        assert_eq!(log.messages["HEARTBEAT"].len(), 3);
        assert_eq!(log.warnings.len(), 1, "{:?}", log.warnings);
        assert!(log.warnings[0].starts_with("1 frame with unknown message ids skipped (ids 10000)"));
    }

    #[test]
    fn includes_must_be_plain_names_and_arrays_must_fit() {
        let hb = r#"<message id="0" name="HEARTBEAT"><field type="uint32_t" name="custom_mode"/></message>"#;
        let top = |inc: &str, extra: &str| {
            format!("<mavlink><include>{inc}</include><messages>{hb}{extra}</messages></mavlink>")
        };
        let read = |xml: String| move |f: &str| (f == "top.xml").then(|| xml.clone()).or(Some("<mavlink/>".into()));
        for bad in ["/etc/passwd", "../x.xml", "a/b.xml", "a\\b.xml", "..", "C:x.xml"] {
            assert!(Dialect::load("top.xml", read(top(bad, ""))).is_err(), "{bad}");
        }
        let huge = r#"<message id="9" name="HUGE"><field type="double[1000000000000000000]" name="x"/></message>
                      <message id="10" name="LONG"><field type="double[200]" name="x"/></message>
                      <message id="11" name="ZERO"><field type="char[0]" name="x"/></message>
                      <message id="12" name="OK"><field type="char[16]" name="x"/></message>
                      <message id="13" name="ODD"><field type="uint8_t" name="a"/><field type="float128_t" name="b"/><field type="uint8_t" name="c"/></message>"#;
        let d = Dialect::load("top.xml", read(top("common.xml", huge))).unwrap();
        assert_eq!(d.files, ["top.xml", "common.xml"]);
        assert!(!d.defs.contains_key(&9) && !d.defs.contains_key(&10) && !d.defs.contains_key(&11));
        assert_eq!(d.defs[&12].len, 16);
        assert!(!d.defs.contains_key(&13), "a field of unknown size leaves the layout unknown");
    }

    /// MISSION_ITEM_INT in wire order.
    fn mission_item(seq: u16, cmd: u16, p1: f32, lat: f64, lon: f64, mission_type: u8) -> Vec<u8> {
        let mut p = Vec::new();
        for v in [p1, 0.0, 0.0, 0.0] {
            p.extend(v.to_le_bytes());
        }
        p.extend(((lat * 1e7) as i32).to_le_bytes());
        p.extend(((lon * 1e7) as i32).to_le_bytes());
        p.extend(100f32.to_le_bytes());
        p.extend(seq.to_le_bytes());
        p.extend(cmd.to_le_bytes());
        p.extend([1, 1, 3, 0, 1, mission_type]); // target sys/comp, frame, current, autocontinue
        p
    }

    #[test]
    fn missions_fences_and_rally_points_from_any_sender() {
        let t0 = 1_700_000_000_000_000u64;
        let mut d = Vec::new();
        d.extend(frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, t0));
        let mut t = t0;
        let mut item = |seq, cmd, p1, lat, lon, ty| {
            t += 50_000;
            frame(73, 255, 190, &mission_item(seq, cmd, p1, lat, lon, ty), true, false, t)
            // GCS upload
        };
        let mut plan = Vec::new();
        plan.extend(item(0, 16, 0.0, -35.36, 149.16, 0));
        plan.extend(item(1, 16, 0.0, -35.37, 149.17, 0));
        for (k, (la, lo)) in [(-35.35, 149.15), (-35.35, 149.18), (-35.38, 149.18)].into_iter().enumerate() {
            plan.extend(item(k as u16, 5001, 3.0, la, lo, 1));
        }
        plan.extend(item(0, 5100, 0.0, -35.365, 149.165, 2));
        d.extend(plan);
        // A second mission ten seconds later, announced as 1 item long, replaces the first.
        let mut count = vec![0u8; 6];
        count[..2].copy_from_slice(&1u16.to_le_bytes());
        count[2..4].copy_from_slice(&[1, 1]);
        d.extend(frame(44, 255, 190, &count, true, false, t0 + 9_900_000));
        d.extend(frame(73, 255, 190, &mission_item(0, 16, 0.0, -35.36, 149.16, 0), true, false, t0 + 10_000_000));
        let log = parse(&d, Dialect::bundled()).unwrap();
        let counts = |k: PlanKind| log.plans.get(k).iter().map(|m| m.items.len()).collect::<Vec<_>>();
        assert_eq!(counts(PlanKind::Mission), [2, 1]);
        assert_eq!(counts(PlanKind::Fence), [3]);
        assert_eq!(counts(PlanKind::Rally), [1]);
        let fence = &log.plans.get(PlanKind::Fence)[0].items;
        assert_eq!((fence[0].cmd, fence[0].params, fence[0].frame), (5001, [3.0, 0.0, 0.0, 0.0], 3));
        assert!((fence[2].lat + 35.38).abs() < 1e-6);
        assert_eq!(log.plans.at(PlanKind::Mission, 1.0), Some(0));
        assert_eq!(log.plans.at(PlanKind::Mission, 20.0), Some(1));
    }

    /// Each item says how its params 5 and 6 came, in a log with both messages from
    /// several senders (whose tables are named apart: `MISSION_ITEM[255:190]`).
    #[test]
    fn items_keep_how_params_5_and_6_were_sent() {
        let t0 = 1_700_000_000_000_000u64;
        // MISSION_ITEM has the same layout, with x and y as floats.
        let plain = |seq, x: f32, y: f32| {
            let mut p = mission_item(seq, 42702, 1.0, 0.0, 0.0, 0);
            p[16..20].copy_from_slice(&x.to_le_bytes());
            p[20..24].copy_from_slice(&y.to_le_bytes());
            p
        };
        let mut d = frame(0, 1, 1, &heartbeat(0, 2, 3, 0), true, false, t0);
        d.extend(frame(39, 1, 1, &plain(0, 0.0, 0.0), true, false, t0 + 50_000));
        d.extend(frame(39, 255, 190, &plain(1, 3.0, -4.0), true, false, t0 + 100_000));
        d.extend(frame(73, 255, 190, &mission_item(2, 16, 0.0, -35.36, 149.16, 0), true, false, t0 + 150_000));
        let log = parse(&d, Dialect::bundled()).unwrap();
        assert!(log.messages.keys().any(|k| k.starts_with("MISSION_ITEM[")), "{:?}", log.messages.keys());
        let items = &log.plans.get(PlanKind::Mission)[0].items;
        assert_eq!(items.iter().map(|m| m.scaled).collect::<Vec<_>>(), [false, false, true]);
        assert_eq!((items[1].lat, items[1].lon), (3.0, -4.0));
        assert!((items[2].lat + 35.36).abs() < 1e-6);
    }

    #[test]
    fn loads_from_directory_following_includes() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("mavlink");
        let d = Dialect::from_dir(&dir).unwrap();
        assert!(d.files.contains(&"minimal.xml".to_string()));
        assert_eq!(d.message_count(), Dialect::bundled().message_count());
        assert!(matches!(Dialect::from_dir(Path::new("/nonexistent")), Err(DialectError::Missing(_))));
    }
}

#[cfg(test)]
mod statustext_tests {
    #[test]
    fn joins_statustext_chunks() {
        let a = "A".repeat(50);
        let txt: Vec<String> = [a.as_str(), "single", "tail"].iter().map(|s| s.to_string()).collect();
        let m = super::statustext(&[1.0, 1.5, 2.0], &[6.0; 3], &txt, Some(&[7.0, 0.0, 7.0]), Some(&[0.0, 0.0, 1.0]));
        let got: Vec<(f64, &str)> = m.iter().map(|m| (m.time, m.text.as_str())).collect();
        assert_eq!(got, [(1.0, format!("{a}tail").as_str()), (1.5, "single")]);
    }

    #[test]
    fn a_full_piece_with_non_ascii_is_not_the_last() {
        // 48 ASCII bytes and a 2-byte 'ä': 50 bytes, 49 chars.
        let a = format!("{}ä", "A".repeat(48));
        let txt = vec![a.clone(), "tail".to_string()];
        let m = super::statustext(&[1.0, 2.0], &[6.0; 2], &txt, Some(&[7.0, 7.0]), Some(&[0.0, 1.0]));
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].text, format!("{a}tail"));
    }
}

#[cfg(test)]
mod walk_tests {
    use super::*;

    /// A decoder's frames, comparable: per table, its rows' offsets and times; and the counts.
    type Summary = (Vec<((u32, u8, u8), Vec<usize>, Vec<f64>)>, Vec<i64>, usize, Vec<(u32, usize)>, u64);

    fn summary(d: &Decoder) -> Summary {
        let mut t: Vec<_> = d
            .tables
            .iter()
            .map(|(k, t)| (*k, t.frames.as_ref().map(|f| f.iter().collect()).unwrap_or_default(), t.time.clone()))
            .collect();
        t.sort_by_key(|x| x.0);
        (t, d.stamps.clone(), d.bad_crc, d.unknown.iter().map(|(a, b)| (*a, *b)).collect(), d.frames)
    }

    /// Walked on every core, a file finds exactly the frames one walk finds, damage and all:
    /// 40 copies of a SITL tlog with text, random bytes, a cut frame and a flipped bit
    /// between them, landing anywhere relative to where the stretches are cut.
    #[test]
    fn walking_on_every_core_finds_what_one_walk_finds() {
        let one = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/logs/copter.tlog")).unwrap();
        let dialect = Dialect::bundled();
        let mut data = Vec::new();
        let mut x = 12345u64;
        for i in 0..40 {
            data.extend(&one);
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            match i % 4 {
                // Timestamped text, as ArduPilot's autotest tlogs hold.
                0 => {
                    data.extend(1_766_000_000_000_000u64.to_be_bytes());
                    data.extend(b"some text \xFD\xFE that isn't MAVLink");
                }
                // Random bytes, sync bytes among them.
                1 => data.extend(
                    (0..(x % 5000) as usize).map(|k| (x >> (k % 56)) as u8 | if k % 7 == 0 { 0xF0 } else { 0 }),
                ),
                // A frame cut short.
                2 => data.extend(&one[8..8 + 20]),
                // A flipped bit inside the copy just added: a bad CRC.
                _ => {
                    let at = data.len() - one.len() / 2;
                    data[at] ^= 0x10;
                }
            }
        }
        assert!(data.len() >= PAR_WALK_MIN, "{}", data.len());
        let mut seq = Decoder::new();
        walk(&data, &dialect.defs, |f| match f {
            Found::Frame(Scan::Frame { msgid, sys, comp, .. }, pos, ts) => {
                seq.add_frame(&dialect.defs[&msgid], (msgid, sys, comp), pos, ts)
            }
            Found::Frame(..) => {}
            Found::Unknown(msgid, ..) => *seq.unknown.entry(msgid).or_default() += 1,
            Found::BadCrc => seq.bad_crc += 1,
        });
        assert!(seq.bad_crc > 0);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(8).build().unwrap();
        let done = std::sync::atomic::AtomicUsize::new(0);
        let par = pool.install(|| walk_parallel(&data, &dialect.defs, &done)).expect("joined in step");
        assert!(summary(&par) == summary(&seq), "the same frames");
        assert_eq!(done.load(std::sync::atomic::Ordering::Relaxed), data.len() - 8, "progress counts every byte");
    }
}
