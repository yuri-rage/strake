//! Whether a firmware's git commit is an ArduPilot release, as Hardware Report checks it: the
//! autopilot's (`VER.GH`, or the hash in its version text) and each DroneCAN node's
//! (`CAND.Version`, the commit AP_Periph builds put there).
//!
//! On request only: it sends GitHub the commits (8 hex digits) and nothing else from the log.
//! First the release tags of ArduPilot's repository, then, for a commit no tag names, the
//! commit itself (a development build) and the branches it heads.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;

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
            Found::Commit { url, .. } => Some(url.clone()),
            Found::Unknown => None,
        }
    }
}

/// What a lookup found, and why it stopped, if it did.
type Lookup = (HashMap<String, Found>, Option<String>);

/// The checks made and the one under way.
#[derive(Default)]
pub struct Releases {
    pub found: HashMap<String, Found>,
    pub error: Option<String>,
    rx: Option<Receiver<Lookup>>,
}

impl Releases {
    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    pub fn get(&self, hash: &str) -> Option<&Found> {
        self.found.get(&hash.to_ascii_lowercase())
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
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let r = crate::util::guarded("The release check", || Ok(lookup(&todo)))
                .unwrap_or_else(|e| (HashMap::new(), Some(e)));
            let _ = tx.send(r);
            ctx.request_repaint();
        });
    }

    /// Take a finished check's results.
    pub fn poll(&mut self) {
        let Some(rx) = &self.rx else { return };
        match rx.try_recv() {
            Ok((found, error)) => {
                self.found.extend(found);
                self.error = error;
                self.rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.rx = None,
        }
    }
}

/// Each hash's answer, and why the lookup stopped, if it did.
fn lookup(hashes: &[String]) -> Lookup {
    let mut out = HashMap::new();
    let tags = match get(&format!("{REPO}/git/refs/tags")) {
        Ok(Some(body)) => match serde_json::from_str::<serde_json::Value>(&body) {
            Ok(v) => v,
            Err(e) => return (out, Some(format!("GitHub's answer could not be read: {e}"))),
        },
        Ok(None) => return (out, Some("GitHub has no tag list for ArduPilot".into())),
        Err(e) => return (out, Some(e)),
    };
    for h in hashes {
        let on = tags_on(&tags, h);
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
            Err(e) => return (out, Some(e)),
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
                return (out, Some(e));
            }
        };
        out.insert(h.clone(), Found::Commit { url, date, branches });
    }
    (out, None)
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

/// The tags (without `refs/tags/`) whose commit starts with `hash`.
fn tags_on(tags: &serde_json::Value, hash: &str) -> Vec<String> {
    tags.as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["object"]["sha"].as_str().is_some_and(|s| s.starts_with(hash)))
        .filter_map(|t| t["ref"].as_str()?.strip_prefix("refs/tags/").map(String::from))
        .collect()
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
        let tags: serde_json::Value = serde_json::from_str(
            r#"[{"ref":"refs/tags/Plane-4.6.3","object":{"sha":"3fc7011a00","type":"commit"}},
                {"ref":"refs/tags/Rover-4.6.3","object":{"sha":"3fc7011a00","type":"commit"}},
                {"ref":"refs/tags/AP_Periph-1.8.0","object":{"sha":"93c5be0311","type":"commit"}}]"#,
        )
        .unwrap();
        assert_eq!(tags_on(&tags, "3fc7011a"), ["Plane-4.6.3", "Rover-4.6.3"]);
        assert_eq!(tags_on(&tags, "93c5be03"), ["AP_Periph-1.8.0"]);
        assert!(tags_on(&tags, "deadbeef").is_empty());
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
    }
}
