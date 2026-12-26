//! File dialogs that start in the folder last used: one folder for opening (logs, a text
//! log, a parameter file), one for saving (exports, parameter files). Both are kept between
//! sessions in `Settings`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Copy)]
pub enum Dir {
    Open,
    Save,
}

static DIRS: Mutex<[Option<PathBuf>; 2]> = Mutex::new([None, None]);

fn slot(d: Dir) -> usize {
    match d {
        Dir::Open => 0,
        Dir::Save => 1,
    }
}

/// A dialog starting in the folder last used for `d`, if it is still there.
pub fn dialog(d: Dir) -> rfd::FileDialog {
    let dlg = rfd::FileDialog::new();
    match get(d).filter(|p| p.is_dir()) {
        Some(dir) => dlg.set_directory(dir),
        None => dlg,
    }
}

/// Note what a dialog for `d` returned: a folder, or a file in one.
pub fn used(d: Dir, p: &Path) {
    let dir = if p.is_dir() { Some(p) } else { p.parent() };
    if let Some(dir) = dir.filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(mut g) = DIRS.lock() {
            g[slot(d)] = Some(dir.to_path_buf());
        }
    }
}

/// The file chosen in a save dialog, with `ext` added if its name was typed without one. The
/// dialog asked about replacing the name as typed only, so a longer name that is taken gets
/// a number (`plot (2).csv`) rather than replacing that file unasked.
pub fn with_extension(p: PathBuf, ext: &str) -> PathBuf {
    if p.extension().is_some() {
        return p;
    }
    // (a link to a file that is gone counts as taken)
    let free = |p: &Path| p.symlink_metadata().is_err();
    let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let numbered = (2..).map(|n| p.with_file_name(format!("{name} ({n}).{ext}")));
    std::iter::once(p.with_extension(ext)).chain(numbered).find(|p| free(p)).expect("a free name")
}

pub fn get(d: Dir) -> Option<PathBuf> {
    DIRS.lock().ok().and_then(|g| g[slot(d)].clone())
}

pub fn set(d: Dir, p: Option<PathBuf>) {
    if let Ok(mut g) = DIRS.lock() {
        g[slot(d)] = p;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_added_extension_never_replaces_a_file() {
        let dir = std::env::temp_dir().join(format!("strake-dialogs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("taken.csv"), "x").unwrap();
        let name = |n: &str| with_extension(dir.join(n), "csv").file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name("new"), "new.csv");
        assert_eq!(name("taken"), "taken (2).csv");
        std::fs::write(dir.join("taken (2).csv"), "x").unwrap();
        assert_eq!(name("taken"), "taken (3).csv");
        // Typed whole: the dialog itself asked.
        assert_eq!(name("taken.csv"), "taken.csv");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("gone"), dir.join("link.csv")).unwrap();
            assert_eq!(name("link"), "link (2).csv");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
