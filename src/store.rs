use std::{fmt::Debug, future::Future, pin::Pin};

use crate::{LogItem, ScheduleMonitor, TaskState, storage};

/// A scoped asynchronous persistence operation.
pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// Data persisted for a real scheduler notification, not an alternate scheduler event API.
#[derive(Clone, Copy, Debug)]
pub struct NewLog<'a> {
    /// Registered task name.
    pub task_name: &'a str,
    /// `starting`, `finished`, `failed` or `skipped`.
    pub kind: &'a str,
    /// Native scheduler duration in milliseconds.
    pub runtime_ms: Option<i64>,
    /// Native process exit code.
    pub exit_code: Option<i32>,
    /// Native failure message.
    pub failure_message: Option<&'a str>,
    /// Opt-in process output read from the native task's output file.
    pub output: Option<&'a str>,
    /// Whether to enqueue a ping when a local ping URL exists.
    pub ping: bool,
}

/// Replaceable persistence for task and log models.
///
/// Defaults use the native database and this monitor's configured tables. Override operations
/// to use application models, connections, scopes or lifecycle hooks. A full replacement must
/// implement the reads, writes and outbox operations together; changing only a write does not
/// redirect other operations. Decorators can delegate to [`DatabaseStore`]. No ORM inheritance
/// or fabricated model callbacks are involved.
pub trait MonitorStore: Debug + Send + Sync + 'static {
    /// Create or validate the selected schema. Never runs on application boot.
    fn migrate<'a>(&'a self, monitor: &'a ScheduleMonitor) -> StoreFuture<'a, ()> {
        Box::pin(storage::migrate(monitor))
    }

    /// Synchronize definitions, optionally retaining obsolete task and log rows.
    fn sync<'a>(&'a self, monitor: &'a ScheduleMonitor, keep_old: bool) -> StoreFuture<'a, ()> {
        Box::pin(storage::sync(monitor, keep_old))
    }

    /// Read persisted task state used by health and remote registration.
    fn tasks<'a>(&'a self, monitor: &'a ScheduleMonitor) -> StoreFuture<'a, Vec<TaskState>> {
        Box::pin(storage::tasks(monitor))
    }

    /// Read a task's logs in insertion order.
    fn logs<'a>(
        &'a self,
        monitor: &'a ScheduleMonitor,
        name: &'a str,
    ) -> StoreFuture<'a, Vec<LogItem>> {
        Box::pin(storage::logs(monitor, name))
    }

    /// Atomically persist a log and its task's health. Return its identifier.
    fn record<'a>(&'a self, monitor: &'a ScheduleMonitor, log: NewLog<'a>) -> StoreFuture<'a, i64> {
        Box::pin(storage::record(monitor, log))
    }

    /// Delete old acknowledged logs without deleting health or pending delivery.
    fn prune<'a>(&'a self, monitor: &'a ScheduleMonitor, days: u32) -> StoreFuture<'a, u64> {
        Box::pin(storage::prune(monitor, days))
    }

    /// Set a ping URL, or clear it and discard pending pings. Set registration time on binding.
    fn set_ping_url<'a>(
        &'a self,
        monitor: &'a ScheduleMonitor,
        name: &'a str,
        url: Option<&'a str>,
    ) -> StoreFuture<'a, ()> {
        Box::pin(storage::set_ping_url(monitor, name, url))
    }

    /// Read pending delivery, optionally restricted to one queued log identifier.
    fn pending_pings<'a>(
        &'a self,
        monitor: &'a ScheduleMonitor,
        limit: u32,
        id: Option<i64>,
    ) -> StoreFuture<'a, Vec<LogItem>> {
        Box::pin(storage::pending_pings(monitor, limit, id))
    }

    /// Read the current destination at delivery time, allowing opt-out to cancel queued work.
    fn ping_url<'a>(
        &'a self,
        monitor: &'a ScheduleMonitor,
        name: &'a str,
    ) -> StoreFuture<'a, Option<String>> {
        Box::pin(storage::ping_url(monitor, name))
    }

    /// Acknowledge delivery or expiry; only successful delivery updates last-pinged time.
    fn acknowledge_ping<'a>(
        &'a self,
        monitor: &'a ScheduleMonitor,
        log: &'a LogItem,
        delivered: bool,
    ) -> StoreFuture<'a, ()> {
        Box::pin(storage::acknowledge_ping(monitor, log, delivered))
    }
}

/// Default native database implementation of [`MonitorStore`].
#[derive(Clone, Copy, Debug, Default)]
pub struct DatabaseStore;

impl MonitorStore for DatabaseStore {}
