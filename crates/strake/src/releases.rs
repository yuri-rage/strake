//! Whether a firmware's git commit is an ArduPilot release, as Hardware Report checks it: the
//! autopilot's (`VER.GH`, or the hash in its version text) and each DroneCAN node's
//! (`CAND.Version`, the commit AP_Periph builds put there).
//!
//! On request only: it sends GitHub the commits (8 hex digits) and nothing else from the log.
//! First the tags of ArduPilot's repository (kept for the session), then, for a commit no tag
//! names, the commit itself (a development build) and the branches it heads.
//!
//! The tags come from the repository's git ref list (what `git ls-remote` reads): one request,
//! outside GitHub's limit of 60 API requests an hour, with the commit of each annotated tag.
//! Hardware Report reads the API's `/git/refs/tags`, where an annotated tag gives its tag
//! object, not its commit, so a commit tagged that way isn't found.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

const REPO: &str = "https://api.github.com/repos/ArduPilot/ardupilot";

/// What GitHub knows of one commit.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// The release tags on it (`Copter-4.6.3`, `AP_Periph-1.8.0`).
    Release(Vec<String>),
    /// In ArduPilot's repository, with no release tag: its page, date (`2022-06-30`) and the
    /// branches it heads.
    Commit { url: String, date: String, branches: Vec<String> },
    /// Not in ArduPilot's repository (a vendor's or someone's own build).
    Unknown,
}

impl Found {
    /// One line for the Info pane.
    pub fn text(&self) -> String {
        match self {
            Found::Release(tags) => format!("Release: {}", tags.join(", ")),
            Found::Commit { date, branches, .. } if branches.is_empty() => {
                format!("Not a release: a commit of {date}")
            }
            Found::Commit { date, branches, .. } => {
                format!("Not a release: a commit of {date}, head of {}", branches.join(", "))
            }
            Found::Unknown => "Not in ArduPilot's repository".into(),
        }
    }

    pub fn url(&self) -> Option<String> {
        match self {
            Found::Release(tags) => tags.first().map(|t| format!("https://github.com/ArduPilot/ardupilot/tree/{t}")),
            Found::Commit { url, .. } => (!url.is_empty()).then(|| url.clone()),
            Found::Unknown => None,
        }
    }
}

/// Each tag's name and commit.
type Tags = Arc<Vec<(String, String)>>;

/// What a lookup found, why it stopped (if it did), and the tags it read.
type Lookup = (HashMap<String, Found>, Option<String>, Option<Tags>);

/// The checks made and the one under way.
#[derive(Default)]
pub struct Releases {
    pub found: HashMap<String, Found>,
    /// Why the last check stopped, with the commits it was asked for.
    error: Option<(Vec<String>, String)>,
    tags: Option<Tags>,
    /// The commits under way, and the answer to come.
    rx: Option<(Vec<String>, Receiver<Lookup>)>,
}

impl Releases {
    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    pub fn get(&self, hash: &str) -> Option<&Found> {
        self.found.get(&hash.to_ascii_lowercase())
    }

    /// Why the last check of any of `hashes` stopped (not another log's).
    pub fn error_for(&self, hashes: &[String]) -> Option<&str> {
        let (asked, e) = self.error.as_ref()?;
        hashes.iter().any(|h| asked.contains(&h.to_ascii_lowercase())).then_some(e.as_str())
    }

    /// Look `hashes` up (those not looked up yet) on a worker.
    pub fn check(&mut self, hashes: Vec<String>, ctx: egui::Context) {
        let todo: Vec<String> = hashes
            .into_iter()
            .map(|h| h.to_ascii_lowercase())
            .filter(|h| !self.found.contains_key(h))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if todo.is_empty() || self.busy() {
            return;
        }
        self.error = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.rx = Some((todo.clone(), rx));
        let tags = self.tags.clone();
        std::thread::spawn(move || {
            let r = crate::util::guarded("The release check", || Ok(lookup(&todo, tags)))
                .unwrap_or_else(|e| (HashMap::new(), Some(e), None));
            let _ = tx.send(r);
            ctx.request_repaint();
        });
    }

    /// Take a finished check's results.
    pub fn poll(&mut self) {
        let Some((asked, rx)) = &self.rx else { return };
        match rx.try_recv() {
            Ok((found, error, tags)) => {
                self.found.extend(found);
                self.error = error.map(|e| (asked.clone(), e));
                if tags.is_some() {
                    self.tags = tags;
                }
                self.rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.rx = None,
        }
    }
}

/// Each hash's answer, and why the lookup stopped, if it did.
fn lookup(hashes: &[String], tags: Option<Tags>) -> Lookup {
    let mut out = HashMap::new();
    let tags = match tags {
        Some(t) => t,
        None => match all_tags() {
            Ok(t) => Arc::new(t),
            Err(e) => return (out, Some(e), None),
        },
    };
    let error = lookup_with(hashes, &tags, &mut out);
    (out, error, Some(tags))
}

/// Every tag of ArduPilot's repository, from its git ref list (about 2 MB, most of it pull
/// requests' refs, left out).
fn all_tags() -> Result<Vec<(String, String)>, String> {
    let url = "https://github.com/ArduPilot/ardupilot.git/info/refs?service=git-upload-pack";
    let body = crate::net::get_bytes(url, 64 << 20)
        .map_err(|e| format!("Could not reach GitHub: {e}"))?
        .ok_or_else(|| "GitHub has no tag list for ArduPilot".to_string())?;
    let tags = parse_refs(&body);
    if tags.is_empty() {
        return Err("GitHub's tag list could not be read".into());
    }
    Ok(tags)
}

/// The tags in a git ref list (pkt-lines of `<sha> <ref>`): each with its commit, which for an
/// annotated tag is on the line of its `^{}` ref.
fn parse_refs(b: &[u8]) -> Vec<(String, String)> {
    let mut tags: Vec<(String, String)> = Vec::new();
    let mut at = 0;
    while let Some(len) = b.get(at..at + 4).and_then(|h| usize::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()) {
        if len < 4 {
            at += 4;
            continue;
        }
        let Some(line) = b.get(at + 4..at + len) else { break };
        at += len;
        // `<sha> <ref>`, the first line with the server's capabilities after a zero byte
        let line = String::from_utf8_lossy(line.split(|&c| c == 0).next().unwrap_or_default());
        let Some((sha, r)) = line.trim_end().split_once(' ') else { continue };
        let Some(name) = r.strip_prefix("refs/tags/") else { continue };
        // git lists an annotated tag's `^{}` line (its commit) right after the tag itself
        match name.strip_suffix("^{}") {
            Some(name) => match tags.last_mut().filter(|t| t.0 == name) {
                Some(t) => t.1 = sha.to_string(),
                None => tags.push((name.to_string(), sha.to_string())),
            },
            None => tags.push((name.to_string(), sha.to_string())),
        }
    }
    tags
}

/// [`lookup`] with the tags read: answers into `out`, and why it stopped, if it did.
fn lookup_with(hashes: &[String], tags: &[(String, String)], out: &mut HashMap<String, Found>) -> Option<String> {
    for h in hashes {
        let on = tags_on(tags, h);
        if !on.is_empty() {
            out.insert(h.clone(), Found::Release(on));
            continue;
        }
        let commit = match get(&format!("{REPO}/commits/{h}")) {
            Ok(Some(body)) => serde_json::from_str::<serde_json::Value>(&body).ok(),
            Ok(None) => {
                out.insert(h.clone(), Found::Unknown);
                continue;
            }
            Err(e) => return Some(e),
        };
        let Some(c) = commit else { continue };
        let sha = c["sha"].as_str().unwrap_or_default().to_string();
        let url = c["html_url"].as_str().unwrap_or_default().to_string();
        let date = c["commit"]["committer"]["date"].as_str().unwrap_or_default().chars().take(10).collect();
        let branches = match get(&format!("{REPO}/commits/{sha}/branches-where-head")) {
            Ok(Some(body)) => serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| {
                    v.as_array().map(|a| a.iter().filter_map(|b| b["name"].as_str().map(String::from)).collect())
                })
                .unwrap_or_default(),
            Ok(None) => Vec::new(),
            Err(e) => {
                out.insert(h.clone(), Found::Commit { url, date, branches: Vec::new() });
                return Some(e);
            }
        };
        out.insert(h.clone(), Found::Commit { url, date, branches });
    }
    None
}

/// A GitHub API page: `None` for a commit it doesn't have (404, or 422 for a hash too short
/// to name one), an error to show for anything else.
fn get(url: &str) -> Result<Option<String>, String> {
    let r = crate::net::get_github(url, 8 << 20).map_err(|e| format!("Could not reach GitHub: {e}"))?;
    match r.status {
        200 => Ok(Some(r.body)),
        404 | 422 => Ok(None),
        403 | 429 => {
            let now =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            Err(match r.reset {
                Some(at) if at > now => {
                    format!("GitHub's limit on lookups was reached: try again in {} minutes", (at - now) / 60 + 1)
                }
                _ => "GitHub's limit on lookups was reached: try again later".into(),
            })
        }
        s => Err(format!("GitHub answered {s}")),
    }
}

/// The tags whose commit starts with `hash`.
fn tags_on(tags: &[(String, String)], hash: &str) -> Vec<String> {
    tags.iter().filter(|(_, sha)| sha.starts_with(hash)).map(|(name, _)| name.clone()).collect()
}

/// The autopilot firmware's commit: `VER.GH`, or the 8 hex digits in brackets in its version
/// text (`ArduCopter V4.6.3 (3fc7011a)`), as a `.tlog` has it.
pub fn firmware_hash(log: &logcore::Log) -> Option<String> {
    if let Some(gh) = log.table("VER").and_then(|t| t.num_at("GH", 0)).filter(|&g| g > 0.0) {
        return Some(format!("{:08x}", gh as u32));
    }
    let fw = log.firmware.as_deref()?;
    let inner = fw.rsplit_once('(')?.1.split_once(')')?.0;
    (inner.len() == 8 && inner.chars().all(|c| c.is_ascii_hexdigit())).then(|| inner.to_ascii_lowercase())
}

/// Every firmware commit in `log` to check: the autopilot's, and each DroneCAN node's.
pub fn hashes(log: &logcore::Log, nodes: &[crate::dronecan::Node]) -> Vec<String> {
    let nodes = nodes.iter().flat_map(|n| &n.info).filter_map(|i| i.commit).map(|c| format!("{c:08x}"));
    firmware_hash(log).into_iter().chain(nodes).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_by_commit() {
        // A ref list as GitHub sends it: a lightweight tag gives its commit; an annotated one
        // its tag object, then its commit on the `^{}` line.
        let pkt = |s: &str| format!("{:04x}{s}", s.len() + 4);
        let list = [
            pkt("# service=git-upload-pack\n"),
            "0000".into(),
            pkt("1111111111 HEAD\0multi_ack side-band-64k\n"),
            pkt("2222222222 refs/heads/master\n"),
            pkt("3fc7011a00 refs/tags/Plane-4.6.3\n"),
            pkt("3fc7011a00 refs/tags/Rover-4.6.3\n"),
            pkt("4444444444 refs/pull/1/head\n"),
            pkt("eaf4fabdc2 refs/tags/AP_Periph-1.8.0\n"),
            pkt("93c5be0311 refs/tags/AP_Periph-1.8.0^{}\n"),
            "0000".into(),
        ]
        .concat();
        let tags = parse_refs(list.as_bytes());
        assert_eq!(tags.len(), 3);
        assert_eq!(tags_on(&tags, "3fc7011a"), ["Plane-4.6.3", "Rover-4.6.3"]);
        assert_eq!(tags_on(&tags, "93c5be03"), ["AP_Periph-1.8.0"]);
        assert!(tags_on(&tags, "deadbeef").is_empty());
        assert!(tags_on(&tags, "eaf4fabd").is_empty(), "an annotated tag's object isn't its commit");
    }

    #[test]
    fn hash_from_version_text() {
        let mut log = logcore::Log::new(logcore::LogFormat::Tlog);
        log.firmware = Some("ArduCopter V4.6.3 (3FC7011A)".into());
        assert_eq!(firmware_hash(&log).as_deref(), Some("3fc7011a"));
        log.firmware = Some("ArduCopter V4.6.3".into());
        assert_eq!(firmware_hash(&log), None);
    }

    #[test]
    fn lines() {
        assert_eq!(Found::Release(vec!["Copter-4.6.3".into()]).text(), "Release: Copter-4.6.3");
        let c = Found::Commit { url: String::new(), date: "2022-06-30".into(), branches: vec!["master".into()] };
        assert_eq!(c.text(), "Not a release: a commit of 2022-06-30, head of master");
        assert_eq!(c.url(), None, "no page without its address");
    }

    /// A failed check's message shows for the logs whose commits it was asked for only.
    #[test]
    fn an_error_is_for_its_own_commits() {
        let r = Releases { error: Some((vec!["3fc7011a".into()], "limit".into())), ..Default::default() };
        assert_eq!(r.error_for(&["3FC7011A".into()]), Some("limit"));
        assert_eq!(r.error_for(&["93c5be03".into()]), None);
    }
}
