//! Load any supported log format, choosing the parser from the file contents.

use logcore::Log;
use std::io::Read;
use std::path::Path;

pub fn load(path: &Path, dialect: &tlog::Dialect) -> anyhow::Result<Log> {
    load_with(path, dialect, None)
}

/// [`load`], with a CSV file read as `csv` says rather than as guessed.
pub fn load_with(path: &Path, dialect: &tlog::Dialect, csv: Option<&logcore::CsvOptions>) -> anyhow::Result<Log> {
    load_progress(path, dialect, csv, &dataflash::Progress::default())
}

/// [`load_with`], reporting a DataFlash or MAVLink log's progress in `progress` (a CSV
/// file leaves it at nothing known: it is parsed whole, and the spinner shows meanwhile).
///
/// A `.tlog` is opened as a `.bin` log is: mapped from `dataflash::MAP_MIN` up where that
/// is safe, and its fields decoded when first read. A CSV file is mapped while it is
/// parsed, so a large one's bytes stay in the system's file cache rather than in the
/// app's memory.
pub fn load_progress(
    path: &Path,
    dialect: &tlog::Dialect,
    csv: Option<&logcore::CsvOptions>,
    progress: &dataflash::Progress,
) -> anyhow::Result<Log> {
    let whole = |parse: &dyn Fn(&[u8]) -> anyhow::Result<Log>| -> anyhow::Result<Log> {
        let mut log = dataflash::with_file(path, &dataflash::Progress::default(), |b: &[u8]| {
            anyhow::ensure!(!b.is_empty(), "empty file");
            let mut log = parse(b)?;
            log.file_size = b.len() as u64;
            Ok(log)
        })?;
        log.path = Some(path.to_path_buf());
        Ok(log)
    };
    if is_csv(path) {
        return whole(&|b| csvlog::parse_bytes(b, csv));
    }
    // The first 16 bytes (fewer in a tiny file): `read` alone may return less than it could.
    let mut head = Vec::with_capacity(16);
    std::fs::File::open(path)?.take(16).read_to_end(&mut head)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    // By name first: a DataFlash log whose first record is damaged may still look like
    // MAVLink at byte 8. Other names are sniffed.
    let is_tlog = match ext.as_str() {
        "tlog" => true,
        "bin" | "log" => false,
        _ => head.len() >= 9 && matches!(head[8], 0xFD | 0xFE) && !head.starts_with(&[0xA3, 0x95]),
    };
    if is_tlog {
        let (data, _, mapped_off_removable) = dataflash::open_bytes(path, progress)?;
        let size = (*data).as_ref().len() as u64;
        let mut log = tlog::parse_bytes_with(data, dialect, |n| progress.reached(n as u64), || progress.restart())?;
        log.path = Some(path.to_path_buf());
        log.file_size = size;
        if mapped_off_removable {
            log.warnings.push(dataflash::MAPPED_OFF_REMOVABLE.into());
        }
        // The walk's per-thread lists, freed (a small log leaves little), as for a `.bin` log.
        if size >= 16 << 20 {
            dataflash::release_freed_memory();
        }
        Ok(log)
    } else {
        Ok(dataflash::parse_file_with(path, |_| true, progress)?)
    }
}

/// A table of numbers, by its name: `.csv`, or `.tsv` for tabs.
pub fn is_csv(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("csv") || e.eq_ignore_ascii_case("tsv"))
}
