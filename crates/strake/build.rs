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
        let refs = git_dir.join("refs");
        if refs.exists() {
            println!("cargo:rerun-if-changed={}", refs.display());
        }
    }
}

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
            return Some(rest.to_string());
        }
    }
    Some(format!("{pkg_ver} ({desc})"))
}
