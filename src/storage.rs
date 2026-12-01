use laravel::db::{self, col, values};

use crate::{NewLog, ScheduleMonitor};

pub(crate) async fn migrate(monitor: &ScheduleMonitor) -> laravel::Result<()> {
    let connection = db::default_connection()?;
    // Check both before creating either: a conflicting schema must not be silently adopted.
    for (name, columns) in [
        (
            monitor.tasks_table.as_str(),
            vec![
                "name",
                "cron_expression",
                "timezone",
                "grace_minutes",
                "registered_at",
                "last_started_at",
                "last_finished_at",
                "last_failed_at",
                "last_completed_at",
                "last_skipped_at",
                "last_result",
                "running",
                "ping_url",
            ],
        ),
        (
            monitor.logs_table.as_str(),
            vec![
                "id",
                "task_name",
                "kind",
                "created_at",
                "runtime_ms",
                "exit_code",
                "failure_message",
                "ping_pending",
            ],
        ),
    ] {
        if connection.schema().has_table(name).await?
            && !connection.schema().has_columns(name, columns).await?
        {
            return Err(std::io::Error::other(format!(
                "monitor table {name} has an incompatible schema; select separate table_names before migrate"
            )).into());
        }
    }
    if !connection
        .schema()
        .has_table(monitor.tasks_table.as_str())
        .await?
    {
        connection
            .schema()
            .create(monitor.tasks_table.as_str(), |table| {
                table.string("name").primary();
                table.string("cron_expression");
                table.string("timezone");
                table.big_integer("grace_minutes");
                table.big_integer("registered_at");
                table.big_integer("last_started_at").nullable();
                table.big_integer("last_finished_at").nullable();
                table.big_integer("last_failed_at").nullable();
                table.big_integer("last_completed_at").nullable();
                table.big_integer("last_skipped_at").nullable();
                table.string("last_result").nullable();
                table.boolean("running").default(false);
                table.text("ping_url").nullable();
                table.big_integer("registered_on_oh_dear_at").nullable();
                table.big_integer("last_pinged_at").nullable();
            })
            .await?;
    }
    if !connection
        .schema()
        .has_table(monitor.logs_table.as_str())
        .await?
    {
        connection
            .schema()
            .create(monitor.logs_table.as_str(), |table| {
                table.id();
                table.string("task_name").index();
                table.string("kind");
                table.big_integer("created_at").index();
                table.big_integer("runtime_ms").nullable();
                table.integer("exit_code").nullable();
                table.text("failure_message").nullable();
                table.boolean("ping_pending");
                table.text("output").nullable();
            })
            .await?;
    }
    // Only a preflighted native schema may receive additive package upgrades.
    for column in ["registered_on_oh_dear_at", "last_pinged_at"] {
        if !connection
            .schema()
            .has_column(monitor.tasks_table.as_str(), column)
            .await?
        {
            connection
                .schema()
                .alter(monitor.tasks_table.as_str(), |table| {
                    table.big_integer(column).nullable();
                })
                .await?;
        }
    }
    if !connection
        .schema()
        .has_column(monitor.logs_table.as_str(), "output")
        .await?
    {
        connection
            .schema()
            .alter(monitor.logs_table.as_str(), |table| {
                table.text("output").nullable();
            })
            .await?;
    }
    Ok(())
}

/// Persisted local definition and health timestamps, stored as UTC epoch milliseconds.
#[derive(Clone, Debug, db::FromRow)]
pub struct TaskState {
    /// Unique monitor name.
    pub name: String,
    /// Local five-field cron expression, not the native carrier expression.
    pub cron_expression: String,
    /// IANA timezone used for execution gating and completion deadlines.
    pub timezone: String,
    /// Allowed completion delay in minutes.
    pub grace_minutes: i64,
    /// First monitored minute; syncing does not reset it.
    pub registered_at: i64,
    /// Most recent start.
    pub last_started_at: Option<i64>,
    /// Most recent success.
    pub last_finished_at: Option<i64>,
    /// Most recent failure.
    pub last_failed_at: Option<i64>,
    /// Most recent success or failure.
    pub last_completed_at: Option<i64>,
    /// Most recent skip; skips do not count as successful completions.
    pub last_skipped_at: Option<i64>,
    /// Most recent terminal event, breaking ties when a fast retry shares a timestamp.
    pub last_result: Option<String>,
    /// A start has been observed without a later completion, regardless of timestamp precision.
    pub running: bool,
    /// Successful remote registration time, in UTC epoch milliseconds.
    pub registered_on_oh_dear_at: Option<i64>,
    /// Most recent acknowledged successful ping, in UTC epoch milliseconds.
    pub last_pinged_at: Option<i64>,
}

/// One real scheduler event. Failed executions have a single failed terminal log.
#[derive(Clone, Debug, db::FromRow)]
pub struct LogItem {
    /// Monotonically increasing database identifier.
    pub id: i64,
    /// Stable monitor name.
    pub task_name: String,
    /// `starting`, `finished`, `failed`, or `skipped`.
    pub kind: String,
    /// UTC epoch milliseconds.
    pub created_at: i64,
    /// Real scheduler duration, not the wall clock's difference between event timestamps.
    pub runtime_ms: Option<i64>,
    /// Process exit code, absent for exceptions or terminated processes.
    pub exit_code: Option<i32>,
    /// Framework failure message, if supplied.
    pub failure_message: Option<String>,
    /// Waiting for explicitly requested Oh Dear delivery.
    pub ping_pending: bool,
    /// Opt-in process output. Callbacks and queued jobs have no captured process output.
    pub output: Option<String>,
}

pub(crate) fn now_ms() -> i64 {
    laravel::now().timestamp().as_millisecond()
}

pub(crate) async fn sync(monitor: &ScheduleMonitor, keep_old: bool) -> laravel::Result<()> {
    db::transaction(async |_| {
        let now = now_ms();
        let minute = now - now.rem_euclid(60_000);
        for task in monitor.tasks.values() {
            let row = values! { name: task.name.clone(), cron_expression: task.expression.clone(), timezone: task.timezone.clone(), grace_minutes: i64::from(task.grace_minutes), registered_at: minute };
            db::table(monitor.tasks_table.as_str()).upsert(row, ["name"], ["cron_expression", "timezone", "grace_minutes"]).await?;
            if !task.monitor_at_oh_dear {
                set_ping_url(monitor, &task.name, None).await?;
            }
        }
        if !keep_old {
            for old in tasks(monitor).await? {
                if !monitor.tasks.contains_key(&old.name) {
                    db::table(monitor.logs_table.as_str()).filter(col("task_name").eq(old.name.clone())).delete().await?;
                    db::table(monitor.tasks_table.as_str()).filter(col("name").eq(old.name)).delete().await?;
                }
            }
        }
        Ok(())
    }).await
}

pub(crate) async fn tasks(monitor: &ScheduleMonitor) -> laravel::Result<Vec<TaskState>> {
    db::table(monitor.tasks_table.as_str())
        .order_by("name")
        .get()
        .await
}

pub(crate) async fn logs(monitor: &ScheduleMonitor, name: &str) -> laravel::Result<Vec<LogItem>> {
    db::table(monitor.logs_table.as_str())
        .filter(col("task_name").eq(name))
        .order_by("id")
        .get()
        .await
}

pub(crate) async fn record(monitor: &ScheduleMonitor, log: NewLog<'_>) -> laravel::Result<i64> {
    db::transaction(async |_| {
        let now = now_ms();
        let column = match log.kind {
            "starting" => "last_started_at",
            "finished" => "last_finished_at",
            "failed" => "last_failed_at",
            _ => "last_skipped_at",
        };
        let mut updates = db::Values::new().set(column, now);
        if log.kind == "starting" {
            updates = updates.set("running", true);
        }
        if matches!(log.kind, "finished" | "failed") {
            updates = updates
                .set("last_completed_at", now)
                .set("last_result", log.kind)
                .set("running", false);
        }
        // Acquire SQLite's write lock before reading, avoiding a deferred read-to-write upgrade.
        db::table(monitor.tasks_table.as_str())
            .filter(col("name").eq(log.task_name))
            .update(updates)
            .await?;
        let task = db::table(monitor.tasks_table.as_str()).filter(col("name").eq(log.task_name));
        let ping_url: Option<Option<String>> = task.select(["ping_url"]).first().await?;
        let Some(ping_url) = ping_url else {
            return Err(crate::RegistrationError::UnknownTask(format!(
                "{}: run schedule-monitor:sync first",
                log.task_name
            ))
            .into());
        };
        let id = db::table(monitor.logs_table.as_str()).insert_get_id(values! {
            task_name: log.task_name, kind: log.kind, created_at: now, runtime_ms: log.runtime_ms,
            exit_code: log.exit_code, failure_message: log.failure_message,
            output: log.output, ping_pending: log.ping && ping_url.is_some()
        }, "id").await?;
        Ok(id)
    })
    .await
}

pub(crate) async fn prune(monitor: &ScheduleMonitor, days: u32) -> laravel::Result<u64> {
    let cutoff = now_ms() - i64::from(days) * 86_400_000;
    db::table(monitor.logs_table.as_str())
        .filter(col("created_at").lt(cutoff) & col("ping_pending").eq(false))
        .delete()
        .await
}

pub(crate) async fn set_ping_url(
    monitor: &ScheduleMonitor,
    name: &str,
    url: Option<&str>,
) -> laravel::Result<()> {
    db::transaction(async |_| {
        let task = db::table(monitor.tasks_table.as_str()).filter(col("name").eq(name));
        if !task.exists().await? {
            return Err(
                crate::RegistrationError::UnknownTask(format!("{name}: sync first")).into(),
            );
        }
        task.update(values! { ping_url: url, registered_on_oh_dear_at: url.map(|_| now_ms()) })
            .await?;
        if url.is_none() {
            db::table(monitor.logs_table.as_str())
                .filter(col("task_name").eq(name))
                .update(values! { ping_pending: false })
                .await?;
        }
        Ok(())
    })
    .await
}

pub(crate) async fn pending_pings(
    monitor: &ScheduleMonitor,
    limit: u32,
    id: Option<i64>,
) -> laravel::Result<Vec<LogItem>> {
    let mut query = db::table(monitor.logs_table.as_str()).filter(col("ping_pending").eq(true));
    if let Some(id) = id {
        query = query.filter(col("id").eq(id));
    }
    query.order_by("id").limit(u64::from(limit)).get().await
}

pub(crate) async fn ping_url(
    monitor: &ScheduleMonitor,
    name: &str,
) -> laravel::Result<Option<String>> {
    let url: Option<Option<String>> = db::table(monitor.tasks_table.as_str())
        .filter(col("name").eq(name))
        .select(["ping_url"])
        .first()
        .await?;
    Ok(url.flatten())
}

pub(crate) async fn acknowledge_ping(
    monitor: &ScheduleMonitor,
    log: &LogItem,
    delivered: bool,
) -> laravel::Result<()> {
    db::transaction(async |_| {
        db::table(monitor.logs_table.as_str())
            .filter(col("id").eq(log.id))
            .update(values! { ping_pending: false })
            .await?;
        if delivered {
            db::table(monitor.tasks_table.as_str())
                .filter(col("name").eq(log.task_name.clone()))
                .update(values! { last_pinged_at: now_ms() })
                .await?;
        }
        Ok(())
    })
    .await
}
