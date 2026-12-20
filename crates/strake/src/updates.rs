//! Notify-only check for newer Strake releases on GitHub.
//!
//! Uses a daily cache and `If-None-Match` ETags so HTTP 304 responses don't count against
//! GitHub's unauthenticated API rate limit.

use crate::net::ConditionalGet;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const RELEASES_URL: &str = "https://api.github.com/repos/yuri-rage/strake/releases?per_page=10";
const CHECK_INTERVAL_SECS: u64 = 86_400;
const CURRENT_VERSION: &str = env!("STRAKE_BUILD_VERSION");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag: String,
    pub url: String,
    pub prerelease: bool,
}

#[derive(Clone, Debug, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Error(String),
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    checked_at: u64,
    etag: Option<String>,
    release: Option<ReleaseInfo>,
    /// Whether `release` was picked with prereleases allowed. A build on the other channel
    /// (stable then a prerelease, or back) must pick again from the whole list.
    #[serde(default)]
    allow_pre: bool,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
}

fn cache_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "ardupilot-tools", "strake").map(|d| d.data_dir().join("release_check.json"))
}

fn load_cache() -> Cache {
    cache_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_cache(cache: &Cache) {
    let Some(path) = cache_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(cache) {
        let _ = crate::util::write_atomic(&path, &bytes);
    }
}

/// Check GitHub for a newer release. Returns `Some(info)` if a newer release is available.
pub fn check(force: bool) -> anyhow::Result<Option<ReleaseInfo>> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut cache = load_cache();
    let same_channel = cache.allow_pre == wants_prereleases(CURRENT_VERSION);
    // A check stamped in the future (the clock was ahead) doesn't hold off the next one.
    let fresh = same_channel && cache.checked_at <= now && now - cache.checked_at < CHECK_INTERVAL_SECS;
    if !force && fresh {
        return Ok(cache.release.filter(offerable));
    }
    // "Not modified" would hand back the other channel's pick: ask for the whole list.
    let etag = if force || !same_channel { None } else { cache.etag.as_deref() };
    let release = match crate::net::get_text_etag(RELEASES_URL, etag, 512 * 1024)? {
        ConditionalGet::NotModified => {
            cache.checked_at = now;
            save_cache(&cache);
            cache.release
        }
        ConditionalGet::Body { text, etag } => {
            let list: Vec<GhRelease> = serde_json::from_str(&text)?;
            let best = pick_latest(&list, CURRENT_VERSION);
            cache =
                Cache { checked_at: now, etag, release: best.clone(), allow_pre: wants_prereleases(CURRENT_VERSION) };
            save_cache(&cache);
            best
        }
    };
    Ok(release.filter(offerable))
}

/// Whether a release may be offered to this build: newer, and a prerelease only to a
/// prerelease build (a cached pick may come from an earlier build on the other channel).
/// Its page must be on GitHub: the link is opened in the browser.
fn offerable(r: &ReleaseInfo) -> bool {
    (wants_prereleases(CURRENT_VERSION) || !r.prerelease)
        && is_newer(&r.tag, CURRENT_VERSION)
        && r.url.starts_with("https://github.com/")
}

/// Whether `version` is a prerelease (`0.1.0-alpha.3`; build metadata after `+` isn't).
fn wants_prereleases(version: &str) -> bool {
    parse_semver(version).is_some_and(|v| v.pre.is_some())
}

fn pick_latest(releases: &[GhRelease], current: &str) -> Option<ReleaseInfo> {
    let allow_pre = wants_prereleases(current);
    let pool = releases.iter().filter(|r| !r.draft && (allow_pre || !r.prerelease));
    let best = pool.max_by(|a, b| cmp_versions(&a.tag_name, &b.tag_name))?;
    Some(ReleaseInfo { tag: best.tag_name.clone(), url: best.html_url.clone(), prerelease: best.prerelease })
}

#[derive(Debug, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Option<Vec<PreId>>,
}

#[derive(Debug, PartialEq, Eq)]
enum PreId {
    Num(u64),
    Str(String),
}

fn parse_semver(s: &str) -> Option<SemVer> {
    let s = s.trim();
    let s = s.split_once(' ').map_or(s, |(a, _)| a);
    let s = s.split_once('+').map_or(s, |(a, _)| a);
    let s = s.strip_prefix('v').unwrap_or(s);
    let (core, pre_str) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (s, None),
    };
    let mut it = core.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next().unwrap_or("0").parse().ok()?;
    let patch = it.next().unwrap_or("0").parse().ok()?;
    let pre = pre_str.map(|p| {
        p.split('.')
            .map(|id| match id.parse::<u64>() {
                Ok(n) => PreId::Num(n),
                Err(_) => PreId::Str(id.to_string()),
            })
            .collect()
    });
    Some(SemVer { major, minor, patch, pre })
}

fn cmp_pre(a: &Option<Vec<PreId>>, b: &Option<Vec<PreId>>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater, // release > prerelease
        (Some(_), None) => Ordering::Less,
        (Some(pa), Some(pb)) => {
            for (ia, ib) in pa.iter().zip(pb.iter()) {
                let ord = match (ia, ib) {
                    (PreId::Num(x), PreId::Num(y)) => x.cmp(y),
                    (PreId::Num(_), PreId::Str(_)) => Ordering::Less,
                    (PreId::Str(_), PreId::Num(_)) => Ordering::Greater,
                    (PreId::Str(x), PreId::Str(y)) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            pa.len().cmp(&pb.len())
        }
    }
}

fn cmp_versions(a: &str, b: &str) -> std::cmp::Ordering {
    match (parse_semver(a), parse_semver(b)) {
        (Some(va), Some(vb)) => {
            (va.major, va.minor, va.patch).cmp(&(vb.major, vb.minor, vb.patch)).then_with(|| cmp_pre(&va.pre, &vb.pre))
        }
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (None, None) => a.cmp(b),
    }
}

/// Returns `true` if `candidate` is strictly newer than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    cmp_versions(candidate, current).is_gt()
}

#[cfg(test)]
mod tests {
    use super::{is_newer, pick_latest, wants_prereleases, GhRelease};

    #[test]
    fn compares_versions_and_prereleases() {
        assert!(is_newer("v0.1.0-alpha.2", "0.1.0-alpha.1"));
        assert!(is_newer("v0.1.0", "0.1.0-alpha.1"));
        assert!(!is_newer("v0.1.0-alpha.1", "0.1.0-alpha.1"));
        assert!(!is_newer("v0.1.0-alpha.1", "0.1.0"));
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("v0.1.1", "0.1.0 (832ae74)"));
        assert!(!is_newer("v0.1.0", "0.1.0 (832ae74)"));
        // Builds after a tag (git describe, as build.rs writes it).
        assert!(!is_newer("v0.2.0", "0.2.0+3.gabcdef"));
        assert!(!is_newer("v0.2.0", "0.2.0+dirty"));
        assert!(is_newer("v0.2.1", "0.2.0+3.gabcdef.dirty"));
        assert!(is_newer("v0.1.0-alpha.4", "0.1.0-alpha.3+1.g9993f84"));
        assert!(!is_newer("v0.1.0-alpha.3", "0.1.0-alpha.3+1.g9993f84"));
    }

    #[test]
    fn offers_prereleases_only_to_prerelease_builds() {
        assert!(wants_prereleases("0.1.0-alpha.3+1.g9993f84"));
        assert!(!wants_prereleases("0.2.0+3.gabcdef.dirty"));
        let rel = |tag: &str, pre: bool| GhRelease {
            tag_name: tag.into(),
            html_url: String::new(),
            draft: false,
            prerelease: pre,
        };
        let list = [rel("v0.3.0-beta.1", true), rel("v0.2.0", false)];
        assert_eq!(pick_latest(&list, "0.2.0").map(|r| r.tag), Some("v0.2.0".into()));
        assert_eq!(pick_latest(&list, "0.2.0-alpha.1").map(|r| r.tag), Some("v0.3.0-beta.1".into()));
        // Only prereleases published: nothing for a stable build.
        assert_eq!(pick_latest(&list[..1], "0.2.0"), None);
    }
}
