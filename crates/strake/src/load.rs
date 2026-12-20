//! Load any supported log format, choosing the parser from the file contents.

use logcore::Log;
use std::io::Read;
use std::path::Path;

pub fn load(path: &Path, dialect: &tlog::Dialect) -> anyhow::Result<Log> {
    // The first 16 bytes (fewer in a tiny file): `read` alone may return less than it could.
    let mut head = Vec::with_capacity(16);
    std::fs::File::open(path)?.take(16).read_to_end(&mut head)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let is_tlog =
        ext == "tlog" || (head.len() >= 9 && matches!(head[8], 0xFD | 0xFE) && !head.starts_with(&[0xA3, 0x95]));
    if is_tlog {
        Ok(tlog::parse_file(path, dialect)?)
    } else {
        Ok(dataflash::parse_file(path)?)
    }
}
