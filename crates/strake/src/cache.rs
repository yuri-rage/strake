//! The cache folder held under the user's limit (Preferences → Storage).
//!
//! - Terrain and imagery (`terrain/`): Strake's own files, one per tile or SRTM cell. A file's
//!   modified time is refreshed when it is used (at most hourly), and the ones used longest
//!   ago are deleted first.
//! - Map tiles (`tiles/`): walkers' HTTP cache, which can't be thinned a file at a time while
//!   the map has it open. Once it holds more than a quarter of the limit, it is cleared at the
//!   next start, before the map opens it.
//! - Parameter descriptions (`params/`): small; counted, never deleted here.
//!
//! The trim runs on a thread: at startup, when the limit changes, and after a tenth of the
//! limit has been downloaded since the last one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

pub const DEFAULT_LIMIT_MB: u32 = 500;
pub const MIN_LIMIT_MB: u32 = 100;
pub const MB: u64 = 1 << 20;

/// Left in the cache folder for the next start: clear the map tiles before opening them.
const TILES_CLEAR_MARK: &str = "tiles.clear";
/// A tile cache being cleared (renamed, then deleted).
const TILES_OLD: &str = "tiles-old-";

static LIMIT: AtomicU64 = AtomicU64::new(DEFAULT_LIMIT_MB as u64 * MB);
/// Bytes written since the last trim began.
static WRITTEN: AtomicU64 = AtomicU64::new(0);
static TRIMMING: AtomicBool = AtomicBool::new(false);
/// A trim was asked for (a new limit, say) while one ran: that one runs again.
static AGAIN: AtomicBool = AtomicBool::new(false);
static USAGE: Mutex<Option<(Usage, Instant)>> = Mutex::new(None);

/// What the cache holds, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub terrain: u64,
    pub tiles: u64,
    pub params: u64,
    /// The map tiles are cleared at the next start.
    pub tiles_cleared_next: bool,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.terrain + self.tiles + self.params
    }
}

/// At startup, before the map opens its tiles: clears them if the last trim asked for it,
/// then trims the rest on a thread.
pub fn start(limit_mb: u32) {
    LIMIT.store(limit_bytes(limit_mb), Ordering::Relaxed);
    let Some(root) = crate::dirs::cache_dir() else { return };
    clear_marked_tiles(&root);
    trim_soon();
}

/// The limit changed (Preferences).
pub fn set_limit(limit_mb: u32) {
    LIMIT.store(limit_bytes(limit_mb), Ordering::Relaxed);
    trim_soon();
}

/// The cache's contents as last measured (`None` before the first trim has finished), and
/// whether a trim is under way. Measured again (and trimmed) when older than `max_age`.
pub fn usage(max_age: Duration) -> (Option<Usage>, bool) {
    let last = *USAGE.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none_or(|(_, at)| at.elapsed() > max_age) {
        trim_soon();
    }
    (last.map(|(u, _)| u), TRIMMING.load(Ordering::Acquire))
}

/// `bytes` were written into the cache.
pub fn wrote(bytes: u64) {
    let total = WRITTEN.fetch_add(bytes, Ordering::Relaxed) + bytes;
    if total > LIMIT.load(Ordering::Relaxed) / 10 {
        trim_soon();
    }
}

/// `path` (a cache file) was used: it becomes the most recent, so it is kept longest.
/// Refreshed at most hourly, so reading tiles doesn't turn into writing them.
pub fn touch(path: &Path) {
    let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else { return };
    let now = SystemTime::now();
    if now.duration_since(modified).is_ok_and(|age| age > Duration::from_secs(3600)) {
        if let Ok(f) = std::fs::File::options().write(true).open(path) {
            let _ = f.set_modified(now);
        }
    }
}

fn limit_bytes(mb: u32) -> u64 {
    u64::from(mb.max(MIN_LIMIT_MB)) * MB
}

/// Start a trim on a thread, or have the one running go again when it ends, so it sees the
/// latest limit (writes since a trim began count toward the next).
fn trim_soon() {
    // Before taking TRIMMING: a running trim that lets go of it after this still sees AGAIN.
    AGAIN.store(true, Ordering::SeqCst);
    if TRIMMING.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(root) = crate::dirs::cache_dir() else {
        TRIMMING.store(false, Ordering::SeqCst);
        return;
    };
    let spawned = std::thread::Builder::new().name("cache-trim".into()).spawn(move || {
        loop {
            AGAIN.store(false, Ordering::SeqCst);
            WRITTEN.store(0, Ordering::Relaxed);
            let u = trim(&root, LIMIT.load(Ordering::Relaxed));
            *USAGE.lock().unwrap_or_else(|e| e.into_inner()) = Some((u, Instant::now()));
            if AGAIN.load(Ordering::SeqCst) {
                continue;
            }
            TRIMMING.store(false, Ordering::SeqCst);
            // Asked for between the check and letting go, with no other trim started since.
            if AGAIN.load(Ordering::SeqCst) && !TRIMMING.swap(true, Ordering::SeqCst) {
                continue;
            }
            break;
        }
    });
    if spawned.is_err() {
        TRIMMING.store(false, Ordering::SeqCst);
    }
}

/// If the last trim marked the map tiles, move them aside (the trim deletes them).
fn clear_marked_tiles(root: &Path) {
    let mark = root.join(TILES_CLEAR_MARK);
    if mark.exists() {
        let old = root.join(format!("{TILES_OLD}{}", std::process::id()));
        let _ = std::fs::rename(root.join("tiles"), old);
        let _ = std::fs::remove_file(mark);
    }
}

/// Hold `root` under `limit` bytes: delete the terrain files used longest ago until it is at
/// 90% of the limit (so the next few downloads don't trim again), and mark the map tiles
/// for clearing when they hold over a quarter of it.
fn trim(root: &Path, limit: u64) -> Usage {
    // Tile caches moved aside at startup.
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(TILES_OLD) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let tiles = files(&root.join("tiles")).iter().map(|f| f.1).sum();
    let params = files(&root.join("params")).iter().map(|f| f.1).sum();
    // Marked, or unmarked again if the limit has since been raised.
    let tiles_cleared_next = tiles > limit / 4;
    if tiles_cleared_next {
        let _ = std::fs::write(root.join(TILES_CLEAR_MARK), b"");
    } else {
        let _ = std::fs::remove_file(root.join(TILES_CLEAR_MARK));
    }
    let terrain_dir = root.join("terrain");
    let mut terrain_files = files(&terrain_dir);
    let mut terrain: u64 = terrain_files.iter().map(|f| f.1).sum();
    if tiles + params + terrain > limit {
        let target = limit / 10 * 9;
        terrain_files.sort_by_key(|f| f.0);
        for (_, size, path) in terrain_files {
            if tiles + params + terrain <= target {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                terrain -= size;
            }
        }
        remove_empty_dirs(&terrain_dir);
    }
    Usage { terrain, tiles, params, tiles_cleared_next }
}

/// The space a file takes on the disk, as `du` and a file manager's "size on disk" count it:
/// thousands of small terrain tiles each fill a whole block, so their lengths alone came
/// to about a tenth less. Never less than the length (a file system may keep a tiny file in
/// its own records, with no block), and the length where the system doesn't say.
fn on_disk(m: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (m.blocks() * 512).max(m.len())
    }
    #[cfg(not(unix))]
    {
        m.len()
    }
}

/// Every file under `dir`: (modified, space on disk, path).
fn files(dir: &Path) -> Vec<(SystemTime, u64, PathBuf)> {
    let mut out = Vec::new();
    let mut walk = vec![dir.to_path_buf()];
    while let Some(d) = walk.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                walk.push(e.path());
            } else if m.is_file() {
                out.push((m.modified().unwrap_or(SystemTime::UNIX_EPOCH), on_disk(&m), e.path()));
            }
        }
    }
    out
}

/// Folders under `dir` left empty (`dir` itself stays).
fn remove_empty_dirs(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            remove_empty_dirs(&e.path());
            // Fails, as it should, while the folder holds anything.
            let _ = std::fs::remove_dir(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test's own, emptied.
    fn root(name: &str) -> PathBuf {
        let r = crate::dirs::cache_dir().unwrap().join("cache-tests").join(name);
        let _ = std::fs::remove_dir_all(&r);
        std::fs::create_dir_all(&r).unwrap();
        r
    }

    /// A file of `kb` KiB, last used `hours_ago`.
    fn file(root: &Path, rel: &str, kb: usize, hours_ago: u64) -> PathBuf {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, vec![0u8; kb << 10]).unwrap();
        let t = SystemTime::now() - Duration::from_secs(hours_ago * 3600);
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        p
    }

    #[test]
    fn terrain_used_longest_ago_goes_first() {
        let r = root("lru");
        // 10 tiles of 100 KiB, tile i last used i hours ago.
        let tiles: Vec<PathBuf> = (0..10).map(|i| file(&r, &format!("terrain/esri/12/{i}/0.jpg"), 100, i)).collect();
        file(&r, "params/Copter-4.6.xml", 100, 500);
        // 1000 KiB, so 1100 with the parameters: over a limit of 800, trimmed to 720.
        let u = trim(&r, 800 << 10);
        let kept: Vec<bool> = tiles.iter().map(|p| p.exists()).collect();
        assert_eq!(kept, [true, true, true, true, true, true, false, false, false, false], "the oldest four go");
        assert_eq!(u, Usage { terrain: 600 << 10, tiles: 0, params: 100 << 10, tiles_cleared_next: false });
        assert!(r.join("params/Copter-4.6.xml").exists(), "parameter descriptions stay");
        assert!(!r.join("terrain/esri/12/9").exists(), "emptied folders go");
        assert!(r.join("terrain/esri/12/0").exists());
    }

    #[test]
    fn under_the_limit_nothing_goes() {
        let r = root("under");
        let p = file(&r, "terrain/srtm1/N12E077.hgt.zip", 100, 1000);
        let u = trim(&r, 1 << 20);
        assert!(p.exists());
        assert_eq!(u.total(), 100 << 10);
    }

    #[test]
    fn a_large_tile_cache_is_cleared_at_the_next_start() {
        let r = root("tiles");
        file(&r, "tiles/content-v2/sha256/ab/cd", 300, 1);
        let u = trim(&r, 1 << 20);
        assert!(u.tiles_cleared_next && r.join(TILES_CLEAR_MARK).exists(), "over a quarter of the limit");
        assert!(r.join("tiles/content-v2/sha256/ab/cd").exists(), "kept while the map may have it open");
        clear_marked_tiles(&r);
        assert!(!r.join("tiles").exists() && !r.join(TILES_CLEAR_MARK).exists());
        let u = trim(&r, 1 << 20);
        assert_eq!(u, Usage::default(), "the old tiles deleted");
        assert!(
            std::fs::read_dir(&r).unwrap().next().is_none(),
            "{:?}",
            std::fs::read_dir(&r).unwrap().collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_raised_limit_keeps_the_tiles() {
        let r = root("raised");
        file(&r, "tiles/content-v2/sha256/ab/cd", 300, 1);
        assert!(trim(&r, 1 << 20).tiles_cleared_next);
        let u = trim(&r, 2 << 20);
        assert!(!u.tiles_cleared_next && !r.join(TILES_CLEAR_MARK).exists(), "no longer over a quarter");
        clear_marked_tiles(&r);
        assert!(r.join("tiles/content-v2/sha256/ab/cd").exists());
    }

    #[test]
    fn using_a_file_makes_it_recent() {
        let r = root("touch");
        let p = file(&r, "terrain/esri/10/1/1.jpg", 1, 48);
        touch(&p);
        let age = SystemTime::now().duration_since(std::fs::metadata(&p).unwrap().modified().unwrap()).unwrap();
        assert!(age < Duration::from_secs(60), "{age:?}");
    }
}
