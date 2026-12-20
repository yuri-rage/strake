//! HTTP downloads (MAVLink definitions, log field names, parameter documentation), with
//! timeouts so a dead or captive network can't leave a download hanging forever.

use std::sync::OnceLock;
use std::time::Duration;

pub const USER_AGENT: &str = concat!("strake/", env!("CARGO_PKG_VERSION"));

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .user_agent(USER_AGENT)
                .timeout_connect(Some(Duration::from_secs(10)))
                .timeout_recv_response(Some(Duration::from_secs(30)))
                // A stalled transfer fails; a slow but moving one gets five minutes.
                .timeout_per_read(Some(Duration::from_secs(30)))
                .timeout_global(Some(Duration::from_secs(300)))
                .build(),
        )
    })
}

/// The body of `url` as text, refusing more than `limit` bytes.
pub fn get_text(url: &str, limit: u64) -> anyhow::Result<String> {
    Ok(agent().get(url).call()?.body_mut().with_config().limit(limit).read_to_string()?)
}
