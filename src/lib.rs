#![doc = include_str!("../README.md")]

mod commands;
mod config;
mod jobs;
mod listeners;
mod oh_dear;
mod provider;
mod storage;
mod store;

use std::collections::BTreeMap;
use std::sync::Arc;

use laravel::foundation::ApplicationBuilder;
use laravel::schedule::{Task, TaskInfo};
use serde::Serialize;

pub use config::Config;
pub use jobs::PingOhDearJob;
pub use oh_dear::{CronCheck, OhDear, OhDearError, OhDearPingFailed, PingReport};
pub use provider::service_provider;
pub use storage::{LogItem, TaskState};
pub use store::{DatabaseStore, MonitorStore, NewLog, StoreFuture};

/// Invalid monitor registration. Database and listener operations use `laravel::Result`.
#[derive(Debug, thiserror::Error)]
pub enum RegistrationError {
    /// The name is empty or is already registered.
    #[error("empty or duplicate monitored task name: {0}")]
    InvalidName(String),
    /// The expression is not a valid five-field cron schedule.
    #[error("invalid cron expression: {0}")]
    InvalidCron(String),
    /// The task is not in the monitor's definitions.
    #[error("unknown monitored task: {0}")]
    UnknownTask(String),
    /// The timezone is not available in the IANA timezone database.
    #[error("unknown IANA timezone: {0}")]
    UnsupportedTimezone(String),
    /// Table names must be distinct, unqualified ASCII SQL identifiers of at most 46 bytes.
    #[error("invalid or duplicate monitor table name: {0}")]
    InvalidTableName(String),
}

/// A named, minute-resolution schedule, defaulting to UTC and five minutes of grace.
#[derive(Clone, Debug)]
pub struct MonitoredTask {
    name: String,
    expression: String,
    timezone: String,
    grace_minutes: u32,
    monitor_at_oh_dear: bool,
    store_output: bool,
}

impl MonitoredTask {
    /// Validate a name and a five-field cron expression.
    pub fn new(
        name: impl Into<String>,
        expression: impl Into<String>,
    ) -> Result<Self, RegistrationError> {
        let name = name.into();
        let expression = expression
            .into()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if name.trim().is_empty() {
            return Err(RegistrationError::InvalidName(name));
        }
        if expression.split_whitespace().count() != 5 {
            return Err(RegistrationError::InvalidCron(expression));
        }
        let task = Self {
            name,
            expression,
            timezone: "UTC".into(),
            grace_minutes: 5,
            monitor_at_oh_dear: true,
            store_output: false,
        };
        task.crontabs()?;
        Ok(task)
    }

    /// Set how many minutes after an expected run it may finish before becoming late.
    #[must_use]
    pub const fn grace_minutes(mut self, minutes: u32) -> Self {
        self.grace_minutes = minutes;
        self
    }

    /// Keep local health and logs but exclude this task from remote synchronization and pings.
    #[must_use]
    pub const fn monitor_at_oh_dear(mut self, enabled: bool) -> Self {
        self.monitor_at_oh_dear = enabled;
        self
    }

    /// Persist process output from the native task's configured output file. Disabled by default.
    /// Configure `send_output_to` on the native task; callbacks and queued jobs have no output file.
    /// Append-mode files include earlier output. Do not capture sensitive or unbounded output.
    #[must_use]
    pub const fn store_output(mut self, enabled: bool) -> Self {
        self.store_output = enabled;
        self
    }

    /// Stable name, also available to custom storage implementations.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The local cron expression, before any timezone carrier is applied.
    #[must_use]
    pub fn expression(&self) -> &str {
        &self.expression
    }

    /// The configured IANA timezone.
    #[must_use]
    pub fn timezone_name(&self) -> &str {
        &self.timezone
    }

    /// Completion grace in elapsed minutes.
    #[must_use]
    pub const fn grace_time_in_minutes(&self) -> u32 {
        self.grace_minutes
    }

    /// Interpret the expression in an IANA timezone instead of UTC.
    ///
    /// Nonexistent local minutes are skipped. Repeated local minutes are due at both real
    /// instants. Registration installs a native predicate, not another scheduler.
    pub fn timezone(mut self, timezone: &str) -> Result<Self, RegistrationError> {
        cronexpr::jiff::tz::TimeZone::get(timezone)
            .map_err(|_| RegistrationError::UnsupportedTimezone(timezone.to_owned()))?;
        self.timezone = timezone.to_owned();
        Ok(self)
    }

    /// Attach this validated definition to a native task without a fallible name lookup.
    ///
    /// Clone the same definition into [`ScheduleMonitor::new`] to persist its events. Configure
    /// it fully before cloning. As with [`ScheduleMonitor::register`], keep its name and cron
    /// unchanged afterwards; add native arguments, hooks and overlap locks normally.
    pub fn register<'a>(&self, task: &'a mut Task) -> &'a mut Task {
        task.name(&self.name).cron(self.native_expression());
        if self.timezone != "UTC" {
            let definition = self.clone();
            task.when(move || {
                let definition = definition.clone();
                async move { definition.is_due(storage::now_ms()) }
            });
        }
        task
    }

    fn native_expression(&self) -> &str {
        if self.timezone == "UTC" {
            &self.expression
        } else {
            "* * * * *"
        }
    }

    fn is_due(&self, timestamp_ms: i64) -> laravel::Result<bool> {
        let timestamp = cronexpr::jiff::Timestamp::from_millisecond(timestamp_ms)?;
        for cron in self.crontabs()? {
            if cron.matches(timestamp)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn crontabs(&self) -> Result<Vec<cronexpr::Crontab>, RegistrationError> {
        let fields: Vec<_> = self.expression.split_whitespace().collect();
        let parse = |fields: &[&str]| {
            cronexpr::parse_crontab(&format!("{} {}", fields.join(" "), self.timezone))
                .map_err(|_| RegistrationError::InvalidCron(self.expression.clone()))
        };
        // The framework uses union semantics when both day fields are restricted.
        if fields[2] != "*" && fields[4] != "*" {
            let mut month_days = fields.clone();
            month_days[4] = "*";
            let mut week_days = fields;
            week_days[2] = "*";
            Ok(vec![parse(&month_days)?, parse(&week_days)?])
        } else {
            Ok(vec![parse(&fields)?])
        }
    }

    fn next_due(&self, after_ms: i64) -> laravel::Result<i64> {
        let after = cronexpr::jiff::Timestamp::from_millisecond(after_ms)?;
        self.crontabs()?
            .iter()
            .filter_map(|cron| cron.find_next(after).ok())
            .map(|next| next.timestamp().as_millisecond())
            .min()
            .ok_or_else(|| RegistrationError::InvalidCron(self.expression.clone()).into())
    }
}

/// Local persistent monitoring attached to the framework's native scheduler events.
#[derive(Clone, Debug)]
pub struct ScheduleMonitor {
    tasks: Arc<BTreeMap<String, MonitoredTask>>,
    send_starting_ping: bool,
    tasks_table: String,
    logs_table: String,
    store: Arc<dyn MonitorStore>,
    oh_dear: Option<OhDear>,
    ping_job: Option<jobs::PingJobFactory>,
}

impl ScheduleMonitor {
    /// Create an explicit registry; duplicate names are rejected rather than silently merged.
    pub fn new(tasks: impl IntoIterator<Item = MonitoredTask>) -> Result<Self, RegistrationError> {
        let mut definitions = BTreeMap::new();
        for task in tasks {
            let name = task.name.clone();
            if definitions.insert(name.clone(), task).is_some() {
                return Err(RegistrationError::InvalidName(name));
            }
        }
        Ok(Self {
            tasks: Arc::new(definitions),
            send_starting_ping: false,
            tasks_table: "monitored_scheduled_tasks".into(),
            logs_table: "monitored_scheduled_task_log_items".into(),
            store: Arc::new(DatabaseStore),
            oh_dear: None,
            ping_job: None,
        })
    }

    /// Select the tables used by migration and every storage operation on this monitor.
    ///
    /// Defaults to `monitored_scheduled_tasks` and `monitored_scheduled_task_log_items`.
    /// Choose separate names if those tables already belong to another schema. Names must
    /// be distinct ignoring case, start with an ASCII letter or underscore, and contain only
    /// ASCII letters, digits or underscores, with at most 46 bytes to leave room for native
    /// index-name suffixes. Configure before cloning or installing; changing names does not
    /// move existing data.
    pub fn table_names(mut self, tasks: &str, logs: &str) -> Result<Self, RegistrationError> {
        for name in [tasks, logs] {
            if name.is_empty()
                || name.len() > 46
                || name.as_bytes()[0].is_ascii_digit()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                return Err(RegistrationError::InvalidTableName(name.to_owned()));
            }
        }
        if tasks.eq_ignore_ascii_case(logs) {
            return Err(RegistrationError::InvalidTableName(logs.to_owned()));
        }
        self.tasks_table = tasks.to_owned();
        self.logs_table = logs.to_owned();
        Ok(self)
    }

    /// Create this monitor's tables on the default framework database, once per migration.
    /// Existing tables must contain the native monitor columns. No tables are converted or dropped.
    pub async fn migrate(&self) -> laravel::Result<()> {
        self.store.migrate(self).await
    }

    /// Select application-owned task/log persistence. Configure before cloning or installation.
    #[must_use]
    pub fn store(mut self, store: impl MonitorStore) -> Self {
        self.store = Arc::new(store);
        self
    }

    /// Read all local definitions, including tasks excluded from remote monitoring.
    pub fn definitions(&self) -> impl Iterator<Item = &MonitoredTask> {
        self.tasks.values()
    }

    /// Register an Oh Dear client for explicit commands and queued delivery. Sends nothing.
    #[must_use]
    pub fn oh_dear(mut self, client: OhDear) -> Self {
        self.oh_dear = Some(client);
        self
    }

    /// Explicitly enable automatic native jobs for newly persisted pending pings.
    /// Select a non-sync queue connection to keep network delivery outside the scheduler.
    #[must_use]
    pub fn queue_pings(self) -> Self {
        self.ping_job(|log_id| PingOhDearJob { log_id })
    }

    /// Replace the native ping job type. The factory receives the persisted log identifier.
    /// Your job controls its own native options and should call `OhDear::ping` to deliver it.
    #[must_use]
    pub fn ping_job<J: laravel::queue::Job>(
        mut self,
        factory: impl Fn(i64) -> J + Send + Sync + 'static,
    ) -> Self {
        self.ping_job = Some(jobs::PingJobFactory::new(factory));
        self
    }

    /// Include starting pings in the durable Oh Dear outbox. Delivery is always explicit.
    #[must_use]
    pub const fn send_starting_ping(mut self, send: bool) -> Self {
        self.send_starting_ping = send;
        self
    }

    /// Apply the definition to a permanently registered native task. Add locks and hooks normally.
    ///
    /// UTC uses the native cron directly. Other zones use an every-minute native carrier with
    /// a `when` predicate from the same zoned cron used for deadlines. Do not override its
    /// cron/name afterwards or add sub-minute repeats. Native listing shows the carrier cron.
    pub fn register<'a>(
        &self,
        name: &str,
        task: &'a mut Task,
    ) -> Result<&'a mut Task, RegistrationError> {
        let definition = self
            .tasks
            .get(name)
            .ok_or_else(|| RegistrationError::UnknownTask(name.to_owned()))?;
        Ok(definition.register(task))
    }

    /// Install real scheduler listeners, injectable monitor state and local console commands.
    ///
    /// Migrate the database and run `schedule-monitor:sync` before the first `schedule:run`.
    /// Unregistered native tasks are ignored. Queued jobs measure dispatch, not worker completion.
    pub fn install(self, builder: ApplicationBuilder) -> ApplicationBuilder {
        builder.with_providers(move |providers| {
            providers.add(service_provider(self));
        })
    }

    fn definition(&self, task: &TaskInfo) -> laravel::Result<Option<&MonitoredTask>> {
        let Some(definition) = self.tasks.get(&task.name) else {
            return Ok(None);
        };
        if definition.native_expression() != task.expression {
            return Err(RegistrationError::InvalidCron(format!(
                "{}: native expression differs from monitor",
                task.name
            ))
            .into());
        }
        Ok(Some(definition))
    }

    /// Upsert local definitions, preserving health history. Optionally remove obsolete tasks/logs.
    /// This never calls Oh Dear. An empty registry with `keep_old = false` removes all local tasks.
    pub async fn sync(&self, keep_old: bool) -> laravel::Result<()> {
        self.store.sync(self, keep_old).await
    }

    /// Read persisted task health at an explicit instant. The grace boundary itself is not late.
    ///
    /// A failure stays failed until a later success; a new start does not erase it. A missed
    /// deadline stays late until a success. Registration starts monitoring at that UTC minute.
    pub async fn statuses(
        &self,
        now: laravel::time::Timestamp,
    ) -> laravel::Result<Vec<TaskStatus>> {
        let mut statuses = Vec::new();
        let states = self.tasks().await?;
        for name in self.tasks.keys() {
            if !states.iter().any(|state| &state.name == name) {
                return Err(RegistrationError::UnknownTask(format!(
                    "{name}: run schedule-monitor:sync first"
                ))
                .into());
            }
        }
        for state in states {
            let Some(task) = self.tasks.get(&state.name) else {
                continue;
            };
            let baseline = state.last_finished_at.unwrap_or(state.registered_at - 1);
            let due = task.next_due(baseline)?;
            let deadline = due + i64::from(task.grace_minutes) * 60_000;
            let health = if state.last_result.as_deref() == Some("failed") {
                Health::Failed
            } else if now.as_millisecond() > deadline {
                Health::Late
            } else if state.running {
                Health::Running
            } else {
                Health::Healthy
            };
            statuses.push(TaskStatus {
                name: state.name,
                health,
                next_due_at: due,
                deadline_at: deadline,
            });
        }
        Ok(statuses)
    }

    /// Delete logs strictly older than `retention_days`, retaining task health and pending pings.
    /// The default pruning command keeps 30 days. All timestamps use the application's clock.
    pub async fn prune(&self, retention_days: u32) -> laravel::Result<u64> {
        self.store.prune(self, retention_days).await
    }

    /// Read persistent logs in insertion order, including skipped runs and runtime milliseconds.
    pub async fn logs(&self, name: &str) -> laravel::Result<Vec<LogItem>> {
        self.store.logs(self, name).await
    }

    /// Read synchronized local task definitions and their persisted health timestamps.
    pub async fn tasks(&self) -> laravel::Result<Vec<TaskState>> {
        self.store.tasks(self).await
    }
}

/// Health of one explicitly registered task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    /// No failed run or missed deadline is outstanding.
    Healthy,
    /// A task started and has not completed, and is still within its grace period.
    Running,
    /// The latest failed run has not been followed by success.
    Failed,
    /// An expected successful completion missed its deadline.
    Late,
}

/// A persisted task's health and next expected successful completion, in UTC epoch milliseconds.
#[derive(Clone, Debug, Serialize)]
pub struct TaskStatus {
    /// Stable task name.
    pub name: String,
    /// Evaluated health.
    pub health: Health,
    /// First expected run after the last success or registration.
    pub next_due_at: i64,
    /// That run's due time plus its grace period.
    pub deadline_at: i64,
}

#[cfg(doctest)]
mod guide {
    include!(concat!(env!("OUT_DIR"), "/documentation.rs"));
}
