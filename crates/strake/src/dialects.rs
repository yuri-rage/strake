//! MAVLink dialect management: XML definitions are loaded at runtime so they can be
//! updated without rebuilding the app.
//!
//! Lookup order:
//! 1. a custom directory chosen by the user (e.g. an ArduPilot checkout or a fork with custom messages)
//! 2. the installed set in `<data dir>/mavlink/` (written by [`install_version`])
//! 3. the copy bundled into the binary
//!
//! Updates come from the ArduPilot/mavlink GitHub repository. [`check_latest`]
//! asks for the newest commit touching the message definitions, and [`install_version`]
//! downloads the top-level dialect plus its includes from that commit into a temp dir.
//! It validates them and then swaps them into place.

use std::path::{Path, PathBuf};
use tlog::Dialect;

const REPO: &str = "ArduPilot/mavlink";
const DEFS_PATH: &str = "message_definitions/v1.0";
const VERSION_FILE: &str = "VERSION";
/// Commit date of the bundled definitions (ISO date).
pub const BUNDLED_DATE: &str = "2026-12-01";

#[derive(Debug, Clone, PartialEq)]
pub struct Version {
    pub sha: String,
    /// ISO-8601 commit date.
    pub date: String,
}

impl Version {
    pub fn bundled() -> Version {
        Version { sha: tlog::BUNDLED_VERSION.to_string(), date: BUNDLED_DATE.to_string() }
    }
    pub fn short(&self) -> &str {
        // By character: a hand-edited VERSION file may hold anything.
        self.sha.char_indices().nth(8).map_or(&self.sha, |(i, _)| &self.sha[..i])
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Bundled,
    Installed(Version),
    Custom(PathBuf),
}

impl Source {
    pub fn describe(&self) -> String {
        match self {
            Source::Bundled => {
                let v = Version::bundled();
                format!("bundled ({} {})", v.short(), v.date)
            }
            Source::Installed(v) => format!("downloaded ({} {})", v.short(), v.date),
            Source::Custom(p) => format!("custom folder {}", p.display()),
        }
    }
    /// The upstream version in use, if known.
    pub fn version(&self) -> Option<Version> {
        match self {
            Source::Bundled => Some(Version::bundled()),
            Source::Installed(v) => Some(v.clone()),
            Source::Custom(_) => None,
        }
    }
}

pub fn install_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "ardupilot-tools", "strake").map(|d| d.data_dir().join("mavlink"))
}

pub fn installed_version(dir: &Path) -> Option<Version> {
    let s = std::fs::read_to_string(dir.join(VERSION_FILE)).ok()?;
    let mut it = s.split_whitespace();
    Some(Version { sha: it.next()?.to_string(), date: it.next().unwrap_or("").to_string() })
}

/// Load the dialect to use. Errors in a custom or installed set fall back to the
/// next source; the reason is returned alongside.
pub fn load_active(custom: Option<&Path>) -> (Dialect, Source, Option<String>) {
    let mut note = None;
    if let Some(dir) = custom {
        match Dialect::from_dir(dir) {
            Ok(d) => return (d, Source::Custom(dir.to_path_buf()), None),
            Err(e) => note = Some(format!("custom dialect folder unusable ({e}); using fallback")),
        }
    }
    if let Some(dir) = install_dir() {
        if let Some(v) = installed_version(&dir) {
            // A newer app build may bundle newer definitions than an old download.
            if v.date.as_str() >= BUNDLED_DATE {
                match Dialect::from_dir(&dir) {
                    Ok(d) => return (d, Source::Installed(v), note),
                    Err(e) => note = Some(format!("downloaded dialect unusable ({e}); using bundled")),
                }
            }
        }
    }
    (Dialect::bundled().clone(), Source::Bundled, note)
}

fn get(url: &str) -> anyhow::Result<String> {
    crate::net::get_text(url, 16 << 20)
}

/// Newest upstream commit that touched the message definitions.
pub fn check_latest() -> anyhow::Result<Version> {
    let url = format!("https://api.github.com/repos/{REPO}/commits?path={DEFS_PATH}&per_page=1");
    let v: serde_json::Value = serde_json::from_str(&get(&url)?)?;
    let c = v.get(0).ok_or_else(|| anyhow::anyhow!("no commits returned"))?;
    let sha = c["sha"].as_str().ok_or_else(|| anyhow::anyhow!("missing sha"))?.to_string();
    // The sha goes into download URLs and the version file: a commit id and nothing else.
    anyhow::ensure!(
        (7..=64).contains(&sha.len()) && sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "unexpected commit id {sha:?}"
    );
    let date = c["commit"]["committer"]["date"].as_str().unwrap_or("").get(..10).unwrap_or("").to_string();
    Ok(Version { sha, date })
}

/// True when `latest` is newer than what `current` provides.
pub fn is_update(current: &Source, latest: &Version) -> bool {
    match current.version() {
        Some(v) => v.sha != latest.sha && latest.date.as_str() >= v.date.as_str(),
        None => false, // custom folders are managed by the user
    }
}

/// A definition file name as MAVLink's use: letters, digits, `_`, `-` and `.`, ending in
/// `.xml`, not starting with a dot.
fn is_definition_file_name(f: &str) -> bool {
    tlog::is_plain_file_name(f)
        && !f.starts_with('.')
        && f.len() > 4
        && f.ends_with(".xml")
        && f.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// The most definition files one version may pull in (the real set is about 15).
const MAX_FILES: usize = 64;

/// Download `version`'s definitions (the top dialect and everything it includes) into `dir`.
fn download_into(dir: &std::path::Path, version: &Version) -> anyhow::Result<Dialect> {
    let mut queue = std::collections::VecDeque::from([tlog::TOP_DIALECT.to_string()]);
    let mut done: Vec<String> = Vec::new();
    while let Some(f) = queue.pop_front() {
        if done.contains(&f) {
            continue;
        }
        // Include names are plain `.xml` file names: nothing that could escape the directory,
        // change the download URL (`?`, `#`, `%`), or overwrite the version file.
        anyhow::ensure!(is_definition_file_name(&f), "refusing suspicious include name {f:?}");
        anyhow::ensure!(done.len() < MAX_FILES, "more than {MAX_FILES} definition files");
        let url = format!("https://raw.githubusercontent.com/{REPO}/{}/{DEFS_PATH}/{f}", version.sha);
        let xml = get(&url).map_err(|e| anyhow::anyhow!("downloading {f}: {e}"))?;
        queue.extend(Dialect::includes_of(&xml));
        std::fs::write(dir.join(&f), xml)?;
        done.push(f);
    }
    let dialect = Dialect::from_dir(dir)?;
    std::fs::write(dir.join(VERSION_FILE), format!("{} {}\n", version.sha, version.date))?;
    Ok(dialect)
}

/// Download `version` into the install dir, validating before replacing the current set.
pub fn install_version(version: &Version) -> anyhow::Result<Dialect> {
    let dest = install_dir().ok_or_else(|| anyhow::anyhow!("no data directory"))?;
    let parent = dest.parent().unwrap();
    std::fs::create_dir_all(parent)?;
    anyhow::ensure!(
        (7..=64).contains(&version.sha.len()) && version.sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "unexpected commit id {:?}",
        version.sha
    );
    // Named for this process: another running copy may be installing too.
    let tmp = parent.join(format!("mavlink.download.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let r = download_into(&tmp, version);
    if r.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let dialect = r?;

    let old = parent.join(format!("mavlink.old.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&old);
    let had_old = dest.exists();
    if had_old {
        if let Err(e) = std::fs::rename(&dest, &old) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e.into());
        }
    }
    if let Err(e) = std::fs::rename(&tmp, &dest) {
        // Put the previous set back so the app keeps working.
        if had_old {
            let _ = std::fs::rename(&old, &dest);
        }
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e.into());
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(dialect)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(sha: &str, date: &str) -> Version {
        Version { sha: sha.into(), date: date.into() }
    }

    #[test]
    fn definition_file_names() {
        for ok in ["ardupilotmega.xml", "common.xml", "uAvionix.xml", "csAirLink.xml", "loweheiser.xml"] {
            assert!(is_definition_file_name(ok), "{ok}");
        }
        for bad in ["VERSION", ".xml", "../common.xml", "a?b.xml", "a#.xml", "a%2F.xml", "c:x.xml", ".hidden.xml"] {
            assert!(!is_definition_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn an_update_is_another_commit_no_older() {
        let have = Source::Installed(v("aaa", "2026-05-01"));
        assert!(is_update(&have, &v("bbb", "2026-06-01")));
        assert!(is_update(&have, &v("bbb", "2026-05-01")), "same day, another commit");
        assert!(!is_update(&have, &v("aaa", "2026-06-01")), "the one installed");
        assert!(!is_update(&have, &v("bbb", "2026-04-01")), "older than installed");
        assert!(!is_update(&Source::Custom(PathBuf::from("/x")), &v("bbb", "2099-01-01")), "user's own folder");
        let bundled = Version::bundled();
        assert!(!is_update(&Source::Bundled, &bundled));
    }

    #[test]
    fn the_version_file_reads_back() {
        let dir = std::env::temp_dir().join(format!("strake-dialect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(installed_version(&dir), None, "nothing installed");
        std::fs::write(dir.join(VERSION_FILE), "0123abcd 2026-05-01\n").unwrap();
        assert_eq!(installed_version(&dir), Some(v("0123abcd", "2026-05-01")));
        std::fs::write(dir.join(VERSION_FILE), "0123abcd\n").unwrap();
        assert_eq!(installed_version(&dir), Some(v("0123abcd", "")), "a date is optional");
        std::fs::write(dir.join(VERSION_FILE), "").unwrap();
        assert_eq!(installed_version(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
