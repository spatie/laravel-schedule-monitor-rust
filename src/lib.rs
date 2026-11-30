#![doc = include_str!("../README.md")]

mod commands;
mod oh_dear;
mod storage;

use std::collections::BTreeMap;
use std::sync::Arc;

use laravel::container::Inject;
use laravel::event::Event;
use laravel::foundation::ApplicationBuilder;
use laravel::schedule::events::{
    ScheduledTaskFailed, ScheduledTaskFinished, ScheduledTaskSkipped, ScheduledTaskStarting,
};
use laravel::schedule::{Task, TaskInfo};
use serde::Serialize;

pub use oh_dear::{CronCheck, OhDear, PingReport};
pub use storage::{LogItem, TaskState, migrate};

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
    /// The native scheduler only supports UTC.
    #[error("the scheduler supports UTC only, not {0}")]
    UnsupportedTimezone(String),
}

/// A named, minute-resolution UTC schedule, with a five-minute default grace period.
#[derive(Clone, Debug)]
pub struct MonitoredTask {
    name: String,
    expression: String,
    grace_minutes: u32,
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
            grace_minutes: 5,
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

    /// Validate the timezone against the real scheduler's UTC-only contract.
    pub fn timezone(self, timezone: &str) -> Result<Self, RegistrationError> {
        if timezone != "UTC" {
            return Err(RegistrationError::UnsupportedTimezone(timezone.to_owned()));
        }
        Ok(self)
    }

    fn crontabs(&self) -> Result<Vec<cronexpr::Crontab>, RegistrationError> {
        let fields: Vec<_> = self.expression.split_whitespace().collect();
        let parse = |fields: &[&str]| {
            cronexpr::parse_crontab(&format!("{} UTC", fields.join(" ")))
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
        })
    }

    /// Include starting pings in the durable Oh Dear outbox. Delivery is always explicit.
    #[must_use]
    pub const fn send_starting_ping(mut self, send: bool) -> Self {
        self.send_starting_ping = send;
        self
    }

    /// Apply the registered name and cron to a real task. Add locks, arguments and hooks normally.
    ///
    /// Do not override its cron/name afterwards or add sub-minute repeats. The event listener
    /// rejects expression drift, but the framework does not expose repeat metadata in events.
    pub fn register<'a>(
        &self,
        name: &str,
        task: &'a mut Task,
    ) -> Result<&'a mut Task, RegistrationError> {
        let definition = self
            .tasks
            .get(name)
            .ok_or_else(|| RegistrationError::UnknownTask(name.to_owned()))?;
        Ok(task.name(name).cron(&definition.expression))
    }

    /// Install real scheduler listeners, injectable monitor state and local console commands.
    ///
    /// Migrate the database and run `schedule-monitor:sync` before the first `schedule:run`.
    /// Unregistered native tasks are ignored. Queued jobs measure dispatch, not worker completion.
    pub fn install(self, builder: ApplicationBuilder) -> ApplicationBuilder {
        builder
            .with_services(move |services| {
                services.instance(self);
            })
            .with_events(|events, _| {
                events.listen(starting);
                events.listen(finished);
                events.listen(failed);
                events.listen(skipped);
            })
            .with_commands(|commands, _| {
                commands.add::<commands::Sync>();
                commands.add::<commands::List>();
                commands.add::<commands::Verify>();
                commands.add::<commands::Prune>();
            })
    }

    fn definition(&self, task: &TaskInfo) -> laravel::Result<Option<&MonitoredTask>> {
        let Some(definition) = self.tasks.get(&task.name) else {
            return Ok(None);
        };
        if definition.expression != task.expression {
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
        storage::sync(self, keep_old).await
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
        let states = storage::tasks().await?;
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
        storage::prune(retention_days).await
    }

    /// Read persistent logs in insertion order, including skipped runs and runtime milliseconds.
    pub async fn logs(&self, name: &str) -> laravel::Result<Vec<LogItem>> {
        storage::logs(name).await
    }

    /// Read synchronized local task definitions and their persisted health timestamps.
    pub async fn tasks(&self) -> laravel::Result<Vec<TaskState>> {
        storage::tasks().await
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

async fn starting(
    event: Event<ScheduledTaskStarting>,
    monitor: Inject<ScheduleMonitor>,
) -> laravel::Result<()> {
    if monitor.definition(&event.task)?.is_some() {
        storage::record(
            &event.task.name,
            "starting",
            None,
            None,
            None,
            monitor.send_starting_ping,
        )
        .await?;
    }
    Ok(())
}

async fn finished(
    event: Event<ScheduledTaskFinished>,
    monitor: Inject<ScheduleMonitor>,
) -> laravel::Result<()> {
    // Failed tasks also emit ScheduledTaskFailed, including failures before a start event.
    if monitor.definition(&event.result.task)?.is_some() && event.result.succeeded() {
        storage::record(
            &event.result.task.name,
            "finished",
            Some(event.result.duration.as_millis() as i64),
            event.result.exit_code,
            None,
            true,
        )
        .await?;
    }
    Ok(())
}

async fn failed(
    event: Event<ScheduledTaskFailed>,
    monitor: Inject<ScheduleMonitor>,
) -> laravel::Result<()> {
    if monitor.definition(&event.result.task)?.is_some() {
        let message = event.result.error.as_ref().map(ToString::to_string);
        storage::record(
            &event.result.task.name,
            "failed",
            Some(event.result.duration.as_millis() as i64),
            event.result.exit_code,
            message.as_deref(),
            true,
        )
        .await?;
    }
    Ok(())
}

async fn skipped(
    event: Event<ScheduledTaskSkipped>,
    monitor: Inject<ScheduleMonitor>,
) -> laravel::Result<()> {
    if monitor.definition(&event.task)?.is_some() {
        storage::record(&event.task.name, "skipped", None, None, None, false).await?;
    }
    Ok(())
}

#[cfg(doctest)]
mod guide {
    include!(concat!(env!("OUT_DIR"), "/documentation.rs"));
}
