use laravel::db::{self, col, values};

use crate::ScheduleMonitor;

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

pub(crate) async fn record(
    monitor: &ScheduleMonitor,
    name: &str,
    kind: &str,
    runtime_ms: Option<i64>,
    exit_code: Option<i32>,
    message: Option<&str>,
    ping: bool,
) -> laravel::Result<()> {
    db::transaction(async |_| {
        let now = now_ms();
        let task = db::table(monitor.tasks_table.as_str()).filter(col("name").eq(name));
        let ping_url: Option<Option<String>> = task.select(["ping_url"]).first().await?;
        let Some(ping_url) = ping_url else {
            return Err(crate::RegistrationError::UnknownTask(format!(
                "{name}: run schedule-monitor:sync first"
            ))
            .into());
        };
        db::table(monitor.logs_table.as_str()).insert(values! {
            task_name: name, kind: kind, created_at: now, runtime_ms: runtime_ms,
            exit_code: exit_code, failure_message: message, ping_pending: ping && ping_url.is_some()
        }).await?;
        let column = match kind {
            "starting" => "last_started_at",
            "finished" => "last_finished_at",
            "failed" => "last_failed_at",
            _ => "last_skipped_at",
        };
        let mut updates = db::Values::new().set(column, now);
        if kind == "starting" {
            updates = updates.set("running", true);
        }
        if matches!(kind, "finished" | "failed") {
            updates = updates
                .set("last_completed_at", now)
                .set("last_result", kind)
                .set("running", false);
        }
        db::table(monitor.tasks_table.as_str())
            .filter(col("name").eq(name))
            .update(updates)
            .await?;
        Ok(())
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
