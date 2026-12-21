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

pub fn get(d: Dir) -> Option<PathBuf> {
    DIRS.lock().ok().and_then(|g| g[slot(d)].clone())
}

pub fn set(d: Dir, p: Option<PathBuf>) {
    if let Ok(mut g) = DIRS.lock() {
        g[slot(d)] = p;
    }
}
