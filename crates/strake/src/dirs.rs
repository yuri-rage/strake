//! Where Strake keeps its files: the platform's folders for an app (on Linux,
//! `~/.config/strake`, `~/.local/share/strake`, `~/.cache/strake`). In tests, a folder of
//! the test run's own instead, so no test reads or changes a user's settings, presets or
//! saved workspaces.

use std::path::PathBuf;

#[cfg(not(test))]
fn project() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("org", "ardupilot-tools", "strake")
}

/// Settings files the user may edit: presets, custom series, saved workspaces.
pub fn config_dir() -> Option<PathBuf> {
    #[cfg(not(test))]
    return project().map(|d| d.config_dir().to_path_buf());
    #[cfg(test)]
    return Some(test_root().join("config"));
}

/// Files Strake writes and keeps: downloaded definitions, recordings, the crash log.
pub fn data_dir() -> Option<PathBuf> {
    #[cfg(not(test))]
    return project().map(|d| d.data_dir().to_path_buf());
    #[cfg(test)]
    return Some(test_root().join("data"));
}

/// Files that can be deleted at any time: map and terrain tiles, parameter descriptions.
pub fn cache_dir() -> Option<PathBuf> {
    #[cfg(not(test))]
    return project().map(|d| d.cache_dir().to_path_buf());
    #[cfg(test)]
    return Some(test_root().join("cache"));
}

/// A new, empty folder for this test run.
#[cfg(test)]
fn test_root() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("strake-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    })
    .clone()
}
