//! HTTP downloads (MAVLink definitions, log field names, parameter documentation), with
//! timeouts so a dead or captive network can't leave a download hanging forever.

use std::sync::OnceLock;
use std::time::Duration;

pub const USER_AGENT: &str = concat!("strake/", env!("CARGO_PKG_VERSION"));

/// Tests never download: what they check can't depend on a network or a server's answer.
fn offline() -> anyhow::Result<()> {
    if cfg!(test) {
        anyhow::bail!("no network in tests");
    }
    Ok(())
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .user_agent(USER_AGENT)
                // Every source is HTTPS: a redirect to plain HTTP is refused.
                .https_only(true)
                .timeout_resolve(Some(Duration::from_secs(10)))
                .timeout_connect(Some(Duration::from_secs(10)))
                .timeout_recv_response(Some(Duration::from_secs(30)))
                // A stalled transfer fails; a slow but moving one gets five minutes.
                .timeout_per_read(Some(Duration::from_secs(30)))
                .timeout_global(Some(Duration::from_secs(300)))
                .build(),
        )
    })
}

/// Response from a conditional GET using `If-None-Match`.
pub enum ConditionalGet {
    NotModified,
    Body { text: String, etag: Option<String> },
}

/// The body of `url` as text, refusing more than `limit` bytes.
pub fn get_text(url: &str, limit: u64) -> anyhow::Result<String> {
    offline()?;
    Ok(agent().get(url).call()?.body_mut().with_config().limit(limit).read_to_string()?)
}

/// The body of `url` as text, refusing more than `limit` bytes; `None` when the server
/// has no such file (404).
pub fn get_text_opt(url: &str, limit: u64) -> anyhow::Result<Option<String>> {
    offline()?;
    match agent().get(url).call() {
        Ok(mut r) => Ok(Some(r.body_mut().with_config().limit(limit).read_to_string()?)),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Conditional GET using an optional `If-None-Match` ETag; returns `NotModified` on HTTP 304.
pub fn get_text_etag(url: &str, etag: Option<&str>, limit: u64) -> anyhow::Result<ConditionalGet> {
    offline()?;
    let mut req = agent().get(url);
    if let Some(tag) = etag {
        req = req.header("If-None-Match", tag);
    }
    let mut resp = req.call()?;
    if resp.status() == 304 {
        return Ok(ConditionalGet::NotModified);
    }
    let new_etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_string);
    let text = resp.body_mut().with_config().limit(limit).read_to_string()?;
    Ok(ConditionalGet::Body { text, etag: new_etag })
}

/// The body of `url` as bytes, refusing more than `limit`; `None` when the server has no
/// such file (404), which tile and elevation servers answer for places they don't cover.
pub fn get_bytes(url: &str, limit: u64) -> anyhow::Result<Option<Vec<u8>>> {
    offline()?;
    match agent().get(url).call() {
        Ok(mut r) => Ok(Some(r.body_mut().with_config().limit(limit).read_to_vec()?)),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// A GitHub API answer, whatever its status: GitHub says why it refused (its rate limit,
/// a commit it doesn't have) in the status and headers.
pub struct GitHubReply {
    pub status: u16,
    pub body: String,
    /// When the rate limit resets, in Unix seconds (`x-ratelimit-reset`), on a refusal.
    pub reset: Option<i64>,
}

/// GET `url` from GitHub's API, refusing more than `limit` bytes.
pub fn get_github(url: &str, limit: u64) -> anyhow::Result<GitHubReply> {
    offline()?;
    let mut r = agent()
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .config()
        .http_status_as_error(false)
        .build()
        .call()?;
    let status = r.status().as_u16();
    let reset = r.headers().get("x-ratelimit-reset").and_then(|v| v.to_str().ok()?.parse().ok());
    let body = r.body_mut().with_config().limit(limit).read_to_string()?;
    Ok(GitHubReply { status, body, reset })
}
