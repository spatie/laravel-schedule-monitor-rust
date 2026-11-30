use std::time::Duration;

/// Runtime policy, installed as a native typed configuration section by the provider.
/// Application configuration runs after these defaults.
#[derive(Clone, Debug)]
pub struct Config {
    /// Default log retention used by the pruning command.
    pub retention_days: u32,
    /// Maximum age of a ping measured from the persisted event, not the latest retry.
    pub ping_lifetime: Duration,
    /// Delay between HTTP attempts within a delivery pass.
    pub retry_delay: Duration,
    /// Number of HTTP attempts per ping. Values below one mean one attempt.
    pub ping_attempts: u32,
    /// Queue selected for explicitly enabled automatic ping jobs.
    pub ping_queue: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            retention_days: 30,
            ping_lifetime: Duration::from_secs(600),
            retry_delay: Duration::from_secs(10),
            ping_attempts: 3,
            ping_queue: None,
        }
    }
}
