use std::path::Path;
use std::process::Command;

fn main() {
    let pkg_ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let ver = git_version(&pkg_ver).unwrap_or(pkg_ver);
    println!("cargo:rustc-env=STRAKE_BUILD_VERSION={ver}");

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let git_dir = Path::new(&manifest_dir).join("../../.git");
    if git_dir.exists() {
        let head = git_dir.join("HEAD");
        if head.exists() {
            println!("cargo:rerun-if-changed={}", head.display());
        }
        // Tags and branches (packed or loose), and the index: staging or committing
        // changes what `--dirty` reports.
        for f in ["refs", "packed-refs", "index"] {
            let p = git_dir.join(f);
            if p.exists() {
                println!("cargo:rerun-if-changed={}", p.display());
            }
        }
        // So does editing a file without staging it, which touches none of those: the
        // crates' sources (a directory is scanned whole). Not the workspace root, which
        // holds `target`.
        println!("cargo:rerun-if-changed={}", Path::new(&manifest_dir).join("..").display());
    }

    embed_windows_icon(&manifest_dir);
}

/// Give `strake.exe` its icon. `embed-resource` finds the Windows SDK's resource compiler
/// itself (or windres on GNU toolchains); `rc.exe` is not on `PATH` in a plain shell or CI.
#[cfg(windows)]
fn embed_windows_icon(manifest_dir: &str) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = Path::new(manifest_dir).join("assets/strake.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
    let rc_path = Path::new(&out_dir).join("strake_icon.rc");
    let ico_escaped = ico.to_string_lossy().replace('\\', "/");
    std::fs::write(&rc_path, format!("1 ICON \"{ico_escaped}\"\n")).expect("write icon .rc");
    // Fail the build rather than ship an icon-less release unnoticed.
    embed_resource::compile_for(&rc_path, ["strake"], embed_resource::NONE)
        .manifest_optional()
        .expect("embed Windows icon");
}

#[cfg(not(windows))]
fn embed_windows_icon(_manifest_dir: &str) {}

fn git_version(pkg_ver: &str) -> Option<String> {
    let out = Command::new("git").args(["describe", "--tags", "--always", "--dirty"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let desc = String::from_utf8(out.stdout).ok()?.trim().to_string();
    if desc.is_empty() {
        return None;
    }
    if let Some(rest) = desc.strip_prefix('v') {
        if rest.starts_with(|c: char| c.is_ascii_digit()) {
            return Some(describe_to_semver(rest));
        }
    }
    Some(format!("{pkg_ver} ({desc})"))
}

/// `git describe`'s suffixes as SemVer build metadata, which version comparison ignores:
/// `0.2.0-3-gabcdef-dirty` → `0.2.0+3.gabcdef.dirty`. Left as they are, they would read as
/// a prerelease (`0.2.0-3…` sorts below `0.2.0`, so the release it was built after would be
/// offered as an update).
fn describe_to_semver(desc: &str) -> String {
    let (rest, dirty) = match desc.strip_suffix("-dirty") {
        Some(r) => (r, true),
        None => (desc, false),
    };
    let mut meta: Vec<&str> = Vec::new();
    let mut base = rest;
    let parts: Vec<&str> = rest.rsplitn(3, '-').collect();
    if let [hash, count, tag] = parts[..] {
        if hash.len() > 1
            && hash.starts_with('g')
            && hash[1..].chars().all(|c| c.is_ascii_hexdigit())
            && !count.is_empty()
            && count.chars().all(|c| c.is_ascii_digit())
        {
            base = tag;
            meta.extend([count, hash]);
        }
    }
    if dirty {
        meta.push("dirty");
    }
    if meta.is_empty() {
        base.to_string()
    } else {
        format!("{base}+{}", meta.join("."))
    }
}
