---
title: Usage
weight: 4
---

Define the monitor once, then apply each definition to the corresponding native scheduler task. `register` sets its stable name and execution schedule. Add arguments, locks and completion hooks through the native task API.

This example runs a harmless callback through the real scheduler and checks the persisted history:

```rust
use laravel::{Application, config::Env};
use laravel::config::database::ConnectionConfig;
use laravel::testing::MakesConsoleRequests;
use spatie_schedule_monitor::{MonitoredTask, ScheduleMonitor};

# laravel::testing::__run(async {
let cleanup = MonitoredTask::new("cleanup", "0 2 * * 1")?
    .timezone("Europe/Brussels")?
    .grace_minutes(45);
let monitor = ScheduleMonitor::new([cleanup.clone()])?
    .table_names("app_scheduled_tasks", "app_scheduled_task_logs")?;
let builder = Application::configure()
    .replace_env(Env::default())
    .with_config(|config, _| {
        let mut connection = ConnectionConfig::new("sqlite::memory:");
        connection.max_connections = 1;
        config.database.default = "monitor".into();
        config.database.add_connection("monitor", connection);
    })
    .with_schedule(move |schedule, _| {
        cleanup.register(schedule.call(|| async {}))
            .without_overlapping();
    });
let app = monitor.clone().install(builder).create();
app.travel_to("2026-11-30T01:00:00Z".parse::<laravel::time::Timestamp>()?);

app.scope(async || monitor.migrate().await).await?;
app.command("schedule-monitor:sync").await.assert_successful();
app.command("schedule:run").await.assert_successful();

app.scope(async || {
    let logs = monitor.logs("cleanup").await?;
    assert_eq!(logs[0].kind, "starting");
    assert_eq!(logs[1].kind, "finished");
    assert_eq!(logs[1].exit_code, Some(0));
    Ok::<_, laravel::Error>(())
}).await?;
# Ok::<_, laravel::Error>(())
# }).unwrap();
```

Select the application's normal MySQL or Postgres connection in production; the in-memory database above is only an executable example. Use `monitor.migrate()` from a migration, not on every web request. It creates missing tables and adds nullable package columns to an existing native schema. Migration preflights both tables before making changes and rejects tables missing the native base columns. It does not convert or drop another application's tables.

## Table names

The defaults are `monitored_scheduled_tasks` and `monitored_scheduled_task_log_items`. If another schema already owns those tables, select unused names with `.table_names(tasks, logs)?` as above. Names must be distinct ignoring case, contain only ASCII letters, digits or underscores, start with a letter or underscore, and be at most 46 bytes long. The length limit leaves room for native index-name suffixes. Qualified database/schema names are not accepted; the package uses the application's default connection.

Configure names before cloning or installing the monitor. Use that same configuration in migrations, commands and workers. Default migration, sync, event listeners, reads, pruning and Oh Dear's outbox all use the selected names. Changing names does not move existing data. An application can leave its existing tables and rows untouched while storing new monitor state separately. A custom `MonitorStore` owns its own model/table mapping; see [customization](customization.md).

## Native registration

Fully configure a `MonitoredTask`, clone it into the monitor, then call its infallible `register(task)` inside `with_schedule`. This avoids a fallible name lookup in a callback that cannot return `Result`. `monitor.register(name, task)?` remains available when a fallible lookup is useful; both use the same registration implementation. Keep cloned definitions identical to the ones installed on the monitor.

For commands, replace `schedule.call(...)` with `schedule.command("command:name --option")`. The monitor observes real exit codes, exceptions and hook failures. Native jobs dispatched to a queue report dispatch success, not worker completion. A synchronous scheduled command that performs a crawl is monitored until it exits. There is no need to detach it to run alongside other tasks.

Install once. Register every task you want monitored, using a unique name per schedule even when two schedules invoke the same command. Definitions alone do not schedule anything. Because the framework cannot enumerate tasks publicly, sync cannot prove that each definition was attached to a native task; an unattached definition eventually becomes late.

`monitor.definitions()` iterates all registered local definitions. `monitor.cron_checks()` contains only remote-enabled tasks, so do not use it to register local schedules when some tasks have `.monitor_at_oh_dear(false)`.

Local output storage is opt-in. Configure `.store_output(true)` on the definition and `.send_output_to(path)` on its native command or process. The monitor reads that file after success or failure. Default definitions store no output; callbacks and queued jobs have no process output file. Append-mode files include earlier runs, and captured output is not size-limited. Keep sensitive or unbounded output out of the monitor database.

The cron expression is minute-resolution. The monitor follows the scheduler's union semantics when both day-of-month and day-of-week are restricted. Do not override the expression after registration. Event handling rejects native expression drift, but the framework does not include sub-minute repeat metadata or explicit-name identity in events.

## Timezones

UTC is the default. `.timezone("Europe/Brussels")?` interprets the cron fields as Brussels wall time. Invalid or unavailable IANA names return `RegistrationError::UnsupportedTimezone`. All persisted event instants and deadline values remain UTC epoch milliseconds.

The framework's cron scheduler is UTC-only. For a non-UTC definition, `register` keeps the native task registered at `* * * * *` and adds a native `when` predicate. That predicate and completion deadlines use the same zoned cron definition. Commands, callbacks and job dispatches retain their native hooks and locks. Carrier minutes outside the local cron produce no monitor logs, pings or expected completions. `schedule:list` shows the carrier cron; `monitor.tasks()` and `cron_checks()` contain the actual local expression and timezone.

Register each task once, even when it is not due at application startup. Do not construct tasks conditionally by the current time or add an hourly predicate in the application. Put monitor registration before any custom predicates, and do not apply native UTC time windows to a local schedule unless that is intentional. The gate reads the application clock when native predicates are evaluated. The framework does not expose its invocation-minute snapshot to predicates, so do not delay these tasks behind a long `blocking()` task or slow predicates. A delayed invocation can miss a local minute; the monitor still expects it and reports it late.

Nonexistent local minutes during a forward clock change are skipped, not shifted. Repeated local minutes during a backward change are due twice, once at each real instant. For Brussels in 2026, daily `02:30` has no occurrence on March 29 and has occurrences at `00:30Z` and `01:30Z` on October 25. A success at the first repeated occurrence leaves the second occurrence expected. Overlap locks still skip an occurrence if the preceding execution is running; a skipped occurrence does not count as success.

Grace uses elapsed minutes, not wall-clock arithmetic. Daily midnight schedules have 23 or 25 elapsed hours between occurrences across Brussels DST changes. A missed daily or weekly deadline stays attached to its original due instant even when a later period passes. Keep the timezone database current on every scheduler and monitoring host so both resolve the same civil times.
