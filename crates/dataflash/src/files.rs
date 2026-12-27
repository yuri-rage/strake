//! Files embedded in a log: ArduPilot logs some files' contents as `FILE` records
//! (`FileName,Offset,Length,Data`, up to 64 bytes each). On arming it logs system files
//! (`@SYS/uarts.txt`, `@SYS/threads.txt`, `@ROMFS/hwdef.dat`, `@SYS/crash_dump.bin` and
//! others, those the board has), and scripting logs each Lua script it loads
//! (`AP_Logger::log_file_content` in the firmware).
//!
//! A file is logged again at each arming, and its contents may have changed in between
//! (`memory.txt`, say): each time it starts again at offset 0. So the records are put
//! back together by offset, one copy per time the file was logged; identical copies are
//! one copy logged several times.

use logcore::Log;

/// Size of one record's `Data`.
const BLOCK: usize = 64;
/// Size of a record's `FileName`.
const NAME_LEN: usize = 16;
/// The largest offset a record is taken at: far past any file ArduPilot logs (a crash dump,
/// the largest, is under 1 MB), so a corrupt offset can't claim gigabytes.
const MAX_OFFSET: f64 = (16 << 20) as f64;

/// A file found in a log, with every copy of it logged.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedFile {
    /// The name as logged: at most 16 characters, so a longer path is cut to its file name
    /// (`defaults.parm` for `@ROMFS/defaults.parm`), and a longer file name is cut short.
    pub name: String,
    /// In the order logged. Copies that hold the same bytes are one copy.
    pub copies: Vec<FileCopy>,
}

impl EmbeddedFile {
    /// Whether the name may have been cut short: it fills all 16 bytes, with no zero after
    /// it (a name exactly 16 characters long looks the same), and has no folder. The firmware
    /// drops the folder from a path longer than 16 characters, so a name that kept its folder
    /// (`@SYS/threads.txt`) was logged whole.
    pub fn name_may_be_cut(&self) -> bool {
        self.name.len() >= NAME_LEN && !self.name.contains('/')
    }
}

/// One copy of a file's contents.
#[derive(Clone, Debug, PartialEq)]
pub struct FileCopy {
    pub data: Vec<u8>,
    /// When each copy with these contents was logged (log time of its first record, in
    /// seconds).
    pub logged: Vec<f64>,
    /// Byte ranges (offset, length) that no record holds, zeros in `data`: records lost
    /// to a damaged log.
    pub missing: Vec<(usize, usize)>,
}

impl FileCopy {
    /// Whether the contents read as text: printable characters, line breaks and tabs.
    /// The zeros of missing ranges aren't counted, and a few other bytes (at most 1 in
    /// 100) are allowed, so a text file damaged in a corrupt log still reads as text.
    pub fn is_text(&self) -> bool {
        let missing = |i: usize| self.missing.iter().any(|&(o, n)| (o..o + n).contains(&i));
        let (mut present, mut other) = (0usize, 0usize);
        for (i, &b) in self.data.iter().enumerate() {
            if missing(i) {
                continue;
            }
            present += 1;
            // Bytes of 0x80 and above are counted as text: UTF-8 (a script's comments).
            if b == 0 || (b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t')) || b == 0x7f {
                other += 1;
            }
        }
        present > 0 && other * 100 <= present
    }
}

/// Every file embedded in `log`, in the order first logged. Empty for a log without
/// `FILE` records, or whose `FILE` data can't be read as bytes (a source that keeps only
/// text).
pub fn embedded_files(log: &Log) -> Vec<EmbeddedFile> {
    let Some(t) = log.table("FILE") else { return Vec::new() };
    let (Some(names), Some(offsets), Some(lengths), Some(data)) =
        (t.bytes("FileName"), t.num("Offset"), t.num("Length"), t.bytes("Data"))
    else {
        return Vec::new();
    };
    // (a record with an offset that can't be one, in a corrupt log, is left out)
    let records = (0..t.len()).filter_map(|i| {
        Some(Record {
            name: name_of(&names[i]),
            offset: offset_of(offsets[i])?,
            data: &data[i][..(lengths[i] as usize).min(BLOCK).min(data[i].len())],
            time: t.time[i],
        })
    });
    assemble(records)
}

/// A record's `Offset`, if it can be one: a whole number from 0 to [`MAX_OFFSET`].
fn offset_of(v: f64) -> Option<usize> {
    ((0.0..=MAX_OFFSET).contains(&v) && v.fract() == 0.0).then_some(v as usize)
}

/// One `FILE` record.
struct Record<'a> {
    name: String,
    offset: usize,
    data: &'a [u8],
    time: f64,
}

/// The name logged: up to its first zero (all 16 bytes when it fills them).
fn name_of(b: &[u8]) -> String {
    let end = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// The files `records` (in the order logged) hold.
fn assemble<'a>(records: impl Iterator<Item = Record<'a>>) -> Vec<EmbeddedFile> {
    // Per file: its finished copies, then the one being put together.
    let mut files: Vec<(String, Vec<FileCopy>, Option<FileCopy>)> = Vec::new();
    for r in records.filter(|r| !r.data.is_empty()) {
        let i = match files.iter().position(|f| f.0 == r.name) {
            Some(i) => i,
            None => {
                files.push((r.name.clone(), Vec::new(), None));
                files.len() - 1
            }
        };
        let (_, done, cur) = &mut files[i];
        let end = r.offset + r.data.len();
        // A record that repeats bytes already there (the same record twice) adds nothing.
        let repeat = |c: &FileCopy| r.offset > 0 && c.data.get(r.offset..end) == Some(r.data);
        // At offset 0, or going back over bytes it doesn't match, it starts a copy.
        let new_copy = match cur {
            None => true,
            Some(c) if repeat(c) => continue,
            Some(c) => r.offset < c.data.len(),
        };
        if new_copy {
            done.extend(cur.take());
            let missing = if r.offset > 0 { vec![(0, r.offset)] } else { Vec::new() };
            *cur = Some(FileCopy { data: vec![0; r.offset], logged: vec![r.time], missing });
        }
        let c = cur.as_mut().unwrap();
        if r.offset > c.data.len() {
            c.missing.push((c.data.len(), r.offset - c.data.len()));
            c.data.resize(r.offset, 0);
        }
        c.data.extend_from_slice(r.data);
    }
    files
        .into_iter()
        .map(|(name, mut done, cur)| {
            done.extend(cur);
            // Identical copies, whole, are one copy logged more than once.
            let mut copies: Vec<FileCopy> = Vec::new();
            for c in done {
                match copies.iter_mut().find(|k| k.missing.is_empty() && c.missing.is_empty() && k.data == c.data) {
                    Some(k) => k.logged.extend(c.logged),
                    None => copies.push(c),
                }
            }
            EmbeddedFile { name, copies }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(name: &str, offset: usize, data: &'static [u8], time: f64) -> Record<'static> {
        Record { name: name.to_string(), offset, data, time }
    }

    /// Records in order make one copy; a file logged again with the same bytes is that
    /// copy logged twice, with other bytes a second copy.
    #[test]
    fn copies_by_offset() {
        let a = [
            rec("a.txt", 0, b"hello ", 1.0),
            rec("b.txt", 0, b"one", 1.5),
            rec("a.txt", 6, b"world", 2.0),
            rec("a.txt", 0, b"hello ", 10.0),
            rec("a.txt", 6, b"world", 10.5),
            rec("a.txt", 0, b"hello ", 20.0),
            rec("a.txt", 6, b"there", 20.5),
        ];
        let f = assemble(a.into_iter());
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].name, "a.txt");
        assert_eq!(f[0].copies.len(), 2);
        assert_eq!(f[0].copies[0].data, b"hello world");
        assert_eq!(f[0].copies[0].logged, [1.0, 10.0]);
        assert_eq!(f[0].copies[1].data, b"hello there");
        assert_eq!(f[0].copies[1].logged, [20.0]);
        assert_eq!(f[1].copies[0].data, b"one");
    }

    /// A corrupt offset (negative, not a number, fractional or past any real file) isn't
    /// taken: no gigabytes of zeros, no copy started at 0.
    #[test]
    fn corrupt_offsets() {
        assert_eq!(offset_of(0.0), Some(0));
        assert_eq!(offset_of(4096.0), Some(4096));
        assert_eq!(offset_of(MAX_OFFSET), Some(16 << 20));
        for v in [-64.0, f64::NAN, f64::INFINITY, 1.5, MAX_OFFSET + 64.0, u32::MAX as f64] {
            assert_eq!(offset_of(v), None, "{v}");
        }
    }

    /// A lost record leaves zeros, listed as missing; a repeated record adds nothing.
    #[test]
    fn gaps_and_repeats() {
        let a = [rec("x", 0, b"ab", 0.0), rec("x", 4, b"ef", 0.1), rec("x", 4, b"ef", 0.2), rec("x", 6, b"g", 0.3)];
        let f = assemble(a.into_iter());
        let c = &f[0].copies[0];
        assert_eq!(c.data, b"ab\0\0efg");
        assert_eq!(c.missing, [(2, 2)]);
        assert_eq!(f[0].copies.len(), 1);
        // A copy whose first record is lost is still a copy, missing its start.
        let f = assemble([rec("x", 0, b"abcd", 0.0), rec("x", 2, b"zz", 5.0)].into_iter());
        assert_eq!(f[0].copies.len(), 2);
        assert_eq!(f[0].copies[1].data, b"\0\0zz");
        assert_eq!(f[0].copies[1].missing, [(0, 2)]);
    }

    /// A SITL log's files, read the same from the log as binary and as text.
    #[test]
    fn sitl_log() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.bin");
        let bin = std::fs::read(path).unwrap();
        let files = embedded_files(&crate::parse_bin(&bin).unwrap());
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["@SYS/uarts.txt", "@SYS/storage.bin"]);
        let (uarts, storage) = (&files[0].copies[0], &files[1].copies[0]);
        assert_eq!((uarts.data.len(), storage.data.len()), (790, 16384));
        assert!(uarts.is_text() && !storage.is_text());
        assert!(std::str::from_utf8(&uarts.data).unwrap().starts_with("UARTV1"));
        assert!(files.iter().all(|f| f.copies.len() == 1 && f.copies[0].missing.is_empty()));
        let text = crate::parse_text(crate::bin_to_text(&bin).as_bytes()).unwrap();
        assert_eq!(embedded_files(&text), files);
    }

    /// A name that fills its 16 bytes may have been cut; a shorter one wasn't.
    #[test]
    fn cut_names() {
        let f = |name: &str| EmbeddedFile { name: name.into(), copies: vec![] };
        assert!(f("G30_Home_Land.lu").name_may_be_cut());
        assert!(!f("@SYS/uarts.txt").name_may_be_cut());
        assert!(!f("@SYS/threads.txt").name_may_be_cut());
    }

    #[test]
    fn text_or_not() {
        let c = |d: &[u8], missing: Vec<(usize, usize)>| FileCopy { data: d.to_vec(), logged: vec![], missing };
        assert!(c(b"a\tb\r\nc", vec![]).is_text());
        assert!(c("-- caf\u{e9}\n".as_bytes(), vec![]).is_text());
        assert!(!c(b"a\0b", vec![]).is_text());
        assert!(!c(&[0; 8], vec![]).is_text());
        // Zeros where records are missing don't count; a stray byte in many doesn't either.
        assert!(c(b"ab\0\0cd", vec![(2, 2)]).is_text());
        let mut long = b"x".repeat(200);
        long[100] = 0x01;
        assert!(c(&long, vec![]).is_text());
        // Nothing but missing bytes isn't text.
        assert!(!c(&[0; 4], vec![(0, 4)]).is_text());
    }

    /// A record with no data adds no file.
    #[test]
    fn empty_records() {
        assert!(assemble([rec("x", 0, b"", 1.0)].into_iter()).is_empty());
    }
}
