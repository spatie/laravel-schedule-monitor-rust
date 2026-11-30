use std::fmt;
use std::time::Duration;

use laravel::db::{self, col, values};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ScheduleMonitor;
use crate::storage;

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
    /// Build Oh Dear definitions without making network requests.
    #[must_use]
    pub fn cron_checks(&self) -> Vec<CronCheck> {
        self.tasks
            .values()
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

    /// Bind an already provisioned ping URL locally. Does not call the external monitor.
    /// Pass `None` to disable future pings and discard any currently pending ones for the task.
    pub async fn set_ping_url(&self, name: &str, url: Option<&str>) -> laravel::Result<()> {
        if !self.tasks.contains_key(name) {
            return Err(crate::RegistrationError::UnknownTask(name.to_owned()).into());
        }
        if let Some(url) = url {
            validate_url(url)?;
        }
        db::transaction(async |_| {
            let updated = db::table(self.tasks_table.as_str())
                .filter(col("name").eq(name))
                .update(values! { ping_url: url })
                .await?;
            if updated == 0
                && !db::table(self.tasks_table.as_str())
                    .filter(col("name").eq(name))
                    .exists()
                    .await?
            {
                return Err(
                    crate::RegistrationError::UnknownTask(format!("{name}: sync first")).into(),
                );
            }
            if url.is_none() {
                db::table(self.logs_table.as_str())
                    .filter(col("task_name").eq(name))
                    .update(values! { ping_pending: false })
                    .await?;
            }
            Ok(())
        })
        .await
    }
}

/// Explicit Oh Dear HTTP operations. Constructing a client and installing listeners sends nothing.
/// Debug output hides API tokens and URLs. Use one outbox consumer to avoid duplicate delivery.
#[derive(Clone)]
pub struct OhDear {
    client: reqwest::Client,
    api_url: String,
    token: String,
}

impl fmt::Debug for OhDear {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OhDear").finish_non_exhaustive()
    }
}

fn validate_url(url: &str) -> laravel::Result<()> {
    let url = reqwest::Url::parse(url).map_err(|_| std::io::Error::other("invalid monitor URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(std::io::Error::other(
            "monitor URL must be HTTP(S) without credentials, query or fragment",
        )
        .into());
    }
    Ok(())
}

impl OhDear {
    /// Create a bounded-time client. Supply the API base URL and token at runtime.
    pub fn new(api_url: &str, token: impl Into<String>) -> laravel::Result<Self> {
        validate_url(api_url)?;
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            api_url: api_url.trim_end_matches('/').to_owned(),
            token: token.into(),
        })
    }

    /// Replace a remote monitor's cron checks and save returned ping URLs locally.
    ///
    /// This is an external write and may remove remote checks absent from this registry.
    /// Call only with explicit authorization for that monitor. Local `sync` never calls this.
    pub async fn sync(&self, monitor_id: u64, monitor: &ScheduleMonitor) -> laravel::Result<()> {
        #[derive(Deserialize)]
        struct RemoteCheck {
            name: String,
            ping_url: String,
        }
        let states = monitor.tasks().await?;
        for name in monitor.tasks.keys() {
            if !states.iter().any(|state| &state.name == name) {
                return Err(crate::RegistrationError::UnknownTask(format!(
                    "{name}: sync locally first"
                ))
                .into());
            }
        }
        let response = self
            .client
            .post(format!(
                "{}/monitors/{monitor_id}/cron-checks/sync",
                self.api_url
            ))
            .bearer_auth(&self.token)
            .json(&json!({ "cron_checks": monitor.cron_checks() }))
            .send()
            .await
            .map_err(reqwest::Error::without_url)?
            .error_for_status()
            .map_err(reqwest::Error::without_url)?;
        let checks: Vec<RemoteCheck> =
            response.json().await.map_err(reqwest::Error::without_url)?;
        let mut seen = std::collections::BTreeSet::new();
        for check in &checks {
            validate_url(&check.ping_url)?;
            if !monitor.tasks.contains_key(&check.name) || !seen.insert(&check.name) {
                return Err(crate::RegistrationError::UnknownTask(check.name.clone()).into());
            }
        }
        if seen.len() != monitor.tasks.len() {
            return Err(std::io::Error::other("incomplete cron check sync response").into());
        }
        db::transaction(async |_| {
            for check in checks {
                monitor
                    .set_ping_url(&check.name, Some(&check.ping_url))
                    .await?;
            }
            Ok(())
        })
        .await
    }

    /// Deliver at most `limit` pending pings, oldest first, expiring pings older than ten minutes.
    ///
    /// A failed HTTP call returns an error and retains that ping for the next invocation.
    /// Successful delivery is at-least-once: a crash before the local acknowledgement may resend.
    /// Run separately from scheduled work; the scheduler never waits for network delivery.
    pub async fn flush_pings(
        &self,
        monitor: &ScheduleMonitor,
        limit: u32,
    ) -> laravel::Result<PingReport> {
        let pending: Vec<storage::LogItem> = db::table(monitor.logs_table.as_str())
            .filter(col("ping_pending").eq(true))
            .order_by("id")
            .limit(u64::from(limit))
            .get()
            .await?;
        let mut report = PingReport::default();
        for log in pending {
            if log.created_at < storage::now_ms() - 600_000 {
                db::table(monitor.logs_table.as_str())
                    .filter(col("id").eq(log.id))
                    .update(values! { ping_pending: false })
                    .await?;
                report.expired += 1;
                continue;
            }
            let url: Option<Option<String>> = db::table(monitor.tasks_table.as_str())
                .filter(col("name").eq(log.task_name.clone()))
                .select(["ping_url"])
                .first()
                .await?;
            let Some(Some(url)) = url else {
                return Err(crate::RegistrationError::UnknownTask(log.task_name).into());
            };
            let data = match log.kind.as_str() {
                "finished" => {
                    json!({"runtime": log.runtime_ms.map(|ms| ms as f64 / 1000.0), "exit_code": log.exit_code})
                }
                "failed" => json!({"failure_message": log.failure_message}),
                _ => json!({}),
            };
            self.client
                .post(format!("{}/{}", url.trim_end_matches('/'), log.kind))
                .json(&data)
                .send()
                .await
                .map_err(reqwest::Error::without_url)?
                .error_for_status()
                .map_err(reqwest::Error::without_url)?;
            db::table(monitor.logs_table.as_str())
                .filter(col("id").eq(log.id))
                .update(values! { ping_pending: false })
                .await?;
            report.sent += 1;
        }
        Ok(report)
    }
}

/// One explicit outbox delivery pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PingReport {
    /// Successfully delivered and acknowledged pings.
    pub sent: u32,
    /// Pings discarded because they were more than ten minutes old.
    pub expired: u32,
}
