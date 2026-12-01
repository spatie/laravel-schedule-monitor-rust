use std::{collections::BTreeSet, fmt, time::Duration};

use laravel::http::{
    Method,
    client::{self, reqwest},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;

use crate::{Config, LogItem, RegistrationError, ScheduleMonitor, storage};

/// A schedule definition sent to Oh Dear, including its explicit IANA timezone.
#[derive(Clone, Debug, Serialize)]
pub struct CronCheck {
    /// Stable monitor name.
    pub name: String,
    /// Always `cron`.
    pub r#type: &'static str,
    /// Five-field local expression.
    pub cron_expression: String,
    /// Completion grace in minutes.
    pub grace_time_in_minutes: u32,
    /// IANA timezone, defaulting to UTC.
    pub server_timezone: String,
    /// Human-readable description.
    pub description: &'static str,
}

impl ScheduleMonitor {
    /// Build remote-enabled definitions without making network requests.
    #[must_use]
    pub fn cron_checks(&self) -> Vec<CronCheck> {
        self.tasks
            .values()
            .filter(|task| task.monitor_at_oh_dear)
            .map(|task| CronCheck {
                name: task.name.clone(),
                r#type: "cron",
                cron_expression: task.expression.clone(),
                grace_time_in_minutes: task.grace_minutes,
                server_timezone: task.timezone.clone(),
                description: "",
            })
            .collect()
    }

    /// Bind an already provisioned ping URL locally. Does not contact the external monitor.
    /// `None` discards pending pings as well. Remote-excluded tasks cannot bind a URL.
    ///
    /// # Errors
    /// Returns a registration error for unknown or remote-excluded tasks,
    /// [`OhDearError::InvalidUrl`] for an invalid URL, or an error from the configured store.
    pub async fn set_ping_url(&self, name: &str, url: Option<&str>) -> laravel::Result<()> {
        let definition = self
            .tasks
            .get(name)
            .ok_or_else(|| RegistrationError::UnknownTask(name.to_owned()))?;
        if let Some(url) = url {
            if !definition.monitor_at_oh_dear {
                return Err(RegistrationError::RemoteMonitoringDisabled(name.to_owned()).into());
            }
            validate_url(url)?;
        }
        self.store.set_ping_url(self, name, url).await
    }
}

/// Explicit HTTP operations. Construction and provider registration send nothing.
/// Debug hides credentials and URLs. Do not run manual flushing alongside queued consumers.
#[derive(Clone)]
pub struct OhDear {
    client: client::Client,
    api_url: String,
    token: String,
    ping_endpoint: Option<String>,
}

impl fmt::Debug for OhDear {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OhDear").finish_non_exhaustive()
    }
}

fn validate_url(url: &str) -> Result<(), OhDearError> {
    let url = reqwest::Url::parse(url).map_err(|_| OhDearError::InvalidUrl)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(OhDearError::InvalidUrl);
    }
    Ok(())
}

#[derive(Deserialize)]
struct RemoteCheck {
    name: String,
    ping_url: String,
    uuid: Option<String>,
}

impl OhDear {
    /// Create a ten-second bounded client. Supply API base URL and token at runtime.
    ///
    /// # Errors
    /// Returns [`OhDearError::InvalidUrl`] unless the base is an HTTP(S) URL without
    /// credentials, query or fragment. An empty token is allowed for ping-only clients.
    pub fn new(api_url: &str, token: impl Into<String>) -> Result<Self, OhDearError> {
        validate_url(api_url)?;
        Ok(Self {
            client: client::Client::new()
                .timeout(Duration::from_secs(10))
                .configure_transport(|transport| {
                    transport
                        .redirect(reqwest::redirect::Policy::none())
                        .retry(reqwest::retry::never())
                }),
            api_url: api_url.trim_end_matches('/').to_owned(),
            token: token.into(),
            ping_endpoint: None,
        })
    }

    /// Use a custom ping origin/path followed by the remote check UUID when binding sync results.
    /// Does not change existing bindings or send requests. Ping requests never include the API token.
    ///
    /// # Errors
    /// Returns [`OhDearError::InvalidUrl`] unless the endpoint is an HTTP(S) URL without
    /// credentials, query or fragment.
    pub fn ping_endpoint(mut self, url: &str) -> Result<Self, OhDearError> {
        validate_url(url)?;
        self.ping_endpoint = Some(url.trim_end_matches('/').to_owned());
        Ok(self)
    }

    async fn api<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        data: Option<serde_json::Value>,
    ) -> laravel::Result<T> {
        if self.token.trim().is_empty() {
            return Err(OhDearError::MissingToken.into());
        }
        let mut request = self
            .client
            .request(method, format!("{}/{}", self.api_url, path))
            .token(&self.token);
        if let Some(data) = data {
            request = request.json(&data);
        }
        Ok(request
            .ensure_successful()
            .await
            .map_err(|error| OhDearError::from_request(&error))?
            .json()
            .map_err(|_| OhDearError::InvalidResponse)?)
    }

    /// Explicitly verify credentials and monitor connectivity with a GET, without mutating it.
    ///
    /// # Errors
    /// Returns [`OhDearError`] for missing credentials, a zero monitor ID, HTTP failure
    /// or an invalid response, wrapped in the native framework error.
    pub async fn verify(&self, monitor_id: u64) -> laravel::Result<()> {
        if monitor_id == 0 {
            return Err(OhDearError::MissingMonitorId.into());
        }
        let _: serde_json::Value = self
            .api(Method::GET, &format!("monitors/{monitor_id}"), None)
            .await?;
        Ok(())
    }

    fn ping_url(&self, check: &RemoteCheck) -> laravel::Result<String> {
        let url = if let Some(endpoint) = &self.ping_endpoint {
            let uuid = check
                .uuid
                .as_deref()
                .filter(|uuid| {
                    !uuid.is_empty() && uuid.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                })
                .ok_or(OhDearError::InvalidResponse)?;
            format!("{endpoint}/{uuid}")
        } else {
            check.ping_url.clone()
        };
        validate_url(&url)?;
        Ok(url)
    }

    async fn local_checks(
        &self,
        monitor: &ScheduleMonitor,
    ) -> laravel::Result<(Vec<CronCheck>, Vec<crate::TaskState>)> {
        let states = monitor.tasks().await?;
        let checks = monitor.cron_checks();
        for check in &checks {
            if !states.iter().any(|state| state.name == check.name) {
                return Err(RegistrationError::NotSynchronized(check.name.clone()).into());
            }
        }
        Ok((checks, states))
    }

    /// Replace remote checks, potentially deleting remote entries absent from this registry.
    /// This external write requires explicit authorization. Local `sync` never calls it.
    ///
    /// # Errors
    /// Returns a storage or registration error if local definitions are not synchronized,
    /// or [`OhDearError`] if the API request or returned bindings are invalid.
    pub async fn sync(&self, monitor_id: u64, monitor: &ScheduleMonitor) -> laravel::Result<()> {
        let (definitions, _) = self.local_checks(monitor).await?;
        let checks: Vec<RemoteCheck> = self
            .api(
                Method::POST,
                &format!("monitors/{monitor_id}/cron-checks/sync"),
                Some(json!({"cron_checks": definitions})),
            )
            .await?;
        let expected: BTreeSet<_> = definitions
            .iter()
            .map(|check| check.name.as_str())
            .collect();
        let mut seen = BTreeSet::new();
        let mut bindings = Vec::new();
        for check in &checks {
            if !expected.contains(check.name.as_str()) || !seen.insert(check.name.as_str()) {
                return Err(OhDearError::InvalidResponse.into());
            }
            bindings.push((&check.name, self.ping_url(check)?));
        }
        if seen != expected {
            return Err(OhDearError::InvalidResponse.into());
        }
        laravel::db::transaction(async |_| {
            for (name, url) in bindings {
                monitor.set_ping_url(name, Some(&url)).await?;
            }
            Ok(())
        })
        .await
    }

    /// Create only locally unregistered remote checks, without replacing or deleting any.
    /// Each successful binding is persisted before the next request. This is an external write.
    ///
    /// # Errors
    /// Returns a storage or registration error if local definitions are not synchronized,
    /// or [`OhDearError`] if the API request or returned binding is invalid.
    pub async fn register_missing(
        &self,
        monitor_id: u64,
        monitor: &ScheduleMonitor,
    ) -> laravel::Result<()> {
        let (checks, states) = self.local_checks(monitor).await?;
        for definition in checks {
            if states.iter().any(|state| {
                state.name == definition.name && state.registered_on_oh_dear_at.is_some()
            }) {
                continue;
            }
            let check: RemoteCheck = self
                .api(
                    Method::POST,
                    &format!("monitors/{monitor_id}/cron-checks"),
                    Some(json!(definition)),
                )
                .await?;
            if check.name != definition.name {
                return Err(OhDearError::InvalidResponse.into());
            }
            monitor
                .set_ping_url(&check.name, Some(&self.ping_url(&check)?))
                .await?;
        }
        Ok(())
    }

    /// Deliver at most `limit` pending entries, oldest first. Uses the typed runtime retry policy.
    /// Failed delivery retains the entry; a crash after HTTP success may cause duplicate delivery.
    ///
    /// # Errors
    /// Returns an error from storage, HTTP delivery or failure-event listeners.
    pub async fn flush_pings(
        &self,
        monitor: &ScheduleMonitor,
        limit: u32,
    ) -> laravel::Result<PingReport> {
        self.deliver(monitor, limit, None).await
    }

    /// Deliver exactly one queued entry if it is still pending. Missing or disabled entries do nothing.
    ///
    /// # Errors
    /// Returns an error from storage, HTTP delivery or failure-event listeners.
    pub async fn ping(
        &self,
        monitor: &ScheduleMonitor,
        log_id: i64,
    ) -> laravel::Result<PingReport> {
        self.deliver(monitor, 1, Some(log_id)).await
    }

    async fn deliver(
        &self,
        monitor: &ScheduleMonitor,
        limit: u32,
        id: Option<i64>,
    ) -> laravel::Result<PingReport> {
        let policy = laravel::config().section::<Config>().clone();
        let lifetime = i64::try_from(policy.ping_lifetime.as_millis()).unwrap_or(i64::MAX);
        let pending = monitor.store.pending_pings(monitor, limit, id).await?;
        let mut report = PingReport::default();
        for log in pending {
            if log.created_at < storage::now_ms().saturating_sub(lifetime) {
                monitor.store.acknowledge_ping(monitor, &log, false).await?;
                report.expired += 1;
                continue;
            }
            let Some(url) = monitor.store.ping_url(monitor, &log.task_name).await? else {
                monitor.store.acknowledge_ping(monitor, &log, false).await?;
                continue;
            };
            let data = match log.kind.as_str() {
                "finished" if monitor.send_starting_ping => json!({"exit_code": log.exit_code}),
                "finished" => {
                    json!({"runtime": log.runtime_ms.map(|ms| ms as f64 / 1000.0), "exit_code": log.exit_code})
                }
                "failed" => json!({"failure_message": log.failure_message}),
                _ => json!({}),
            };
            for attempt in 1..=policy.ping_attempts.max(1) {
                let response = self
                    .client
                    .post(format!("{}/{}", url.trim_end_matches('/'), log.kind))
                    .json(&data)
                    .ensure_successful()
                    .await;
                match response {
                    Ok(_) => break,
                    Err(error) if attempt == policy.ping_attempts.max(1) => {
                        laravel::event::dispatch(OhDearPingFailed {
                            log,
                            attempts: attempt,
                            status: error.response().map(|response| response.status().as_u16()),
                        })
                        .await?;
                        return Err(OhDearError::from_request(&error).into());
                    }
                    Err(_) => laravel::task::sleep(policy.retry_delay).await,
                }
            }
            monitor.store.acknowledge_ping(monitor, &log, true).await?;
            report.sent += 1;
        }
        Ok(report)
    }
}

/// Safe HTTP failure details without secret ping paths, request headers or response bodies.
#[derive(Clone, Debug, thiserror::Error)]
pub enum OhDearError {
    /// A URL is malformed or includes unsupported components. The input is never included.
    #[error("monitor URL must be HTTP(S) without credentials, query or fragment")]
    InvalidUrl,
    /// API operations require a nonempty token; ping-only delivery does not.
    #[error("Oh Dear API token is missing")]
    MissingToken,
    /// A monitor ID must be greater than zero.
    #[error("Oh Dear monitor id is missing")]
    MissingMonitorId,
    /// The native HTTP client could not complete a successful request.
    #[error("Oh Dear request failed (status {status:?}, timeout {timed_out})")]
    Request {
        /// HTTP status when a response arrived.
        status: Option<u16>,
        /// Whether the request timed out.
        timed_out: bool,
    },
    /// A successful API response did not match the expected JSON shape.
    #[error("invalid Oh Dear API response")]
    InvalidResponse,
}

impl OhDearError {
    fn from_request(error: &client::Error) -> Self {
        Self::Request {
            status: error.response().map(|response| response.status().as_u16()),
            timed_out: error.is_timeout(),
        }
    }
}

/// Dispatched through the native event dispatcher after a ping's HTTP attempts are exhausted.
/// Intentionally omits credentials, ping URLs, request headers and response bodies.
#[derive(Clone, Debug)]
pub struct OhDearPingFailed {
    /// Pending persisted event; it remains available for a later retry.
    pub log: LogItem,
    /// HTTP attempts made in this delivery pass.
    pub attempts: u32,
    /// HTTP status, absent for transport errors.
    pub status: Option<u16>,
}

/// One explicit outbox delivery pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PingReport {
    /// Successfully delivered and acknowledged pings.
    pub sent: u32,
    /// Pings discarded because they exceeded the configured lifetime.
    pub expired: u32,
}
