use std::collections::{BTreeMap, btree_map::Entry};
use std::sync::Arc;

use laravel::foundation::ApplicationBuilder;
use laravel::schedule::{Task, TaskInfo};

use crate::{
    DatabaseStore, Health, LogItem, MonitorStore, MonitoredTask, OhDear, PingOhDearJob,
    RegistrationError, TaskState, TaskStatus, jobs, service_provider,
};

/// Local persistent monitoring attached to the framework's native scheduler events.
#[derive(Clone, Debug)]
pub struct ScheduleMonitor {
    pub(crate) tasks: Arc<BTreeMap<String, MonitoredTask>>,
    pub(crate) send_starting_ping: bool,
    pub(crate) tasks_table: String,
    pub(crate) logs_table: String,
    pub(crate) store: Arc<dyn MonitorStore>,
    pub(crate) oh_dear: Option<OhDear>,
    pub(crate) ping_job: Option<jobs::PingJobFactory>,
}

impl ScheduleMonitor {
    /// Create an explicit registry; duplicate names are rejected rather than silently merged.
    ///
    /// # Errors
    /// Returns [`RegistrationError::InvalidName`] when two definitions share a name.
    pub fn new(tasks: impl IntoIterator<Item = MonitoredTask>) -> Result<Self, RegistrationError> {
        let mut definitions = BTreeMap::new();
        for task in tasks {
            match definitions.entry(task.name.clone()) {
                Entry::Vacant(entry) => {
                    entry.insert(task);
                }
                Entry::Occupied(entry) => {
                    return Err(RegistrationError::InvalidName(entry.key().clone()));
                }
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
    ///
    /// # Errors
    /// Returns [`RegistrationError::InvalidTableName`] for invalid or colliding identifiers.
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
        tasks.clone_into(&mut self.tasks_table);
        logs.clone_into(&mut self.logs_table);
        Ok(self)
    }

    /// Create this monitor's tables on the default framework database, once per migration.
    /// Existing tables must contain the native monitor columns. No tables are converted or dropped.
    ///
    /// # Errors
    /// Returns a storage error, including [`RegistrationError::IncompatibleSchema`] when
    /// an existing table lacks required columns.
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
    ///
    /// # Errors
    /// Returns [`RegistrationError::UnknownTask`] when the name is not registered.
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

    pub(crate) fn definition(&self, task: &TaskInfo) -> laravel::Result<Option<&MonitoredTask>> {
        let Some(definition) = self.tasks.get(&task.name) else {
            return Ok(None);
        };
        if definition.native_expression() != task.expression {
            return Err(RegistrationError::ExpressionMismatch(task.name.clone()).into());
        }
        Ok(Some(definition))
    }

    /// Upsert local definitions, preserving health history. Optionally remove obsolete tasks/logs.
    /// This never calls Oh Dear. An empty registry with `keep_old = false` removes all local tasks.
    ///
    /// # Errors
    /// Returns an error if the configured store cannot synchronize definitions.
    pub async fn sync(&self, keep_old: bool) -> laravel::Result<()> {
        self.store.sync(self, keep_old).await
    }

    /// Read persisted task health at an explicit instant. The grace boundary itself is not late.
    ///
    /// A failure stays failed until a later success; a new start does not erase it. A missed
    /// deadline stays late until a success. Registration starts monitoring at that UTC minute.
    /// Use [`Self::status`] to read synchronized tasks while another awaits sync.
    ///
    /// # Errors
    /// Returns a storage or schedule error, or [`RegistrationError::NotSynchronized`]
    /// when a definition has no persisted state.
    pub async fn statuses(
        &self,
        now: laravel::time::Timestamp,
    ) -> laravel::Result<Vec<TaskStatus>> {
        let mut statuses = Vec::new();
        let states = self.tasks().await?;
        for name in self.tasks.keys() {
            if !states.iter().any(|state| &state.name == name) {
                return Err(RegistrationError::NotSynchronized(name.clone()).into());
            }
        }
        for state in states {
            let Some(task) = self.tasks.get(&state.name) else {
                continue;
            };
            statuses.push(status(task, state, now)?);
        }
        Ok(statuses)
    }

    /// Read one task's persisted health at an explicit instant, as [`Self::statuses`] does.
    ///
    /// Returns `None` until sync persists the definition. Unlike `statuses`, a definition
    /// that is not synchronized yet does not hide the health of the others.
    ///
    /// # Errors
    /// Returns [`RegistrationError::UnknownTask`] when the name is not registered, or a
    /// storage or schedule error.
    pub async fn status(
        &self,
        name: &str,
        now: laravel::time::Timestamp,
    ) -> laravel::Result<Option<TaskStatus>> {
        let task = self
            .tasks
            .get(name)
            .ok_or_else(|| RegistrationError::UnknownTask(name.to_owned()))?;
        let state = self
            .tasks()
            .await?
            .into_iter()
            .find(|state| state.name == name);
        state.map(|state| status(task, state, now)).transpose()
    }

    /// Delete logs strictly older than `retention_days`, retaining task health and pending pings.
    /// The default pruning command keeps 30 days. All timestamps use the application's clock.
    ///
    /// # Errors
    /// Returns an error if the configured store cannot prune logs.
    pub async fn prune(&self, retention_days: u32) -> laravel::Result<u64> {
        self.store.prune(self, retention_days).await
    }

    /// Read persistent logs in insertion order, including skipped runs and runtime milliseconds.
    ///
    /// # Errors
    /// Returns an error if the configured store cannot read logs.
    pub async fn logs(&self, name: &str) -> laravel::Result<Vec<LogItem>> {
        self.store.logs(self, name).await
    }

    /// Read synchronized local task definitions and their persisted health timestamps.
    ///
    /// # Errors
    /// Returns an error if the configured store cannot read task state.
    pub async fn tasks(&self) -> laravel::Result<Vec<TaskState>> {
        self.store.tasks(self).await
    }
}

fn status(
    task: &MonitoredTask,
    state: TaskState,
    now: laravel::time::Timestamp,
) -> laravel::Result<TaskStatus> {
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
    Ok(TaskStatus {
        name: state.name,
        health,
        next_due_at: due,
        deadline_at: deadline,
    })
}
