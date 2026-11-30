---
title: Usage
weight: 4
---

Define the monitor once, then apply each definition to the corresponding native scheduler task. `register` sets both its stable name and its five-field cron expression. Add arguments, locks and completion hooks through the native task API.

This example runs a harmless callback through the real scheduler and checks the persisted history:

```rust
use laravel::{Application, config::Env};
use laravel::config::database::ConnectionConfig;
use laravel::testing::MakesConsoleRequests;
use spatie_schedule_monitor::{MonitoredTask, ScheduleMonitor, migrate};

# laravel::testing::__run(async {
let monitor = ScheduleMonitor::new([
    MonitoredTask::new("cleanup", "0 2 * * 1")?.grace_minutes(45),
])?;
let registration = monitor.clone();
let builder = Application::configure()
    .replace_env(Env::default())
    .with_config(|config, _| {
        let mut connection = ConnectionConfig::new("sqlite::memory:");
        connection.max_connections = 1;
        config.database.default = "monitor".into();
        config.database.add_connection("monitor", connection);
    })
    .with_schedule(move |schedule, _| {
        registration.register("cleanup", schedule.call(|| async {}))
            .expect("cleanup is registered")
            .without_overlapping();
    });
let app = monitor.clone().install(builder).create();
app.travel_to("2026-11-30T02:00:00Z".parse::<laravel::time::Timestamp>()?);

app.scope(async || migrate().await).await?;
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

Select the application's normal MySQL or Postgres connection in production; the in-memory database above is only an executable example. Use `migrate()` from a migration, not on every web request. It creates two new tables and leaves existing tables intact. An existing table from a different schema needs an explicit migration before use.

For commands, replace `schedule.call(...)` with `schedule.command("command:name --option")`. The monitor observes real exit codes, exceptions and hook failures. Native jobs dispatched to a queue report dispatch success, not worker completion. A synchronous scheduled command that performs a crawl is monitored until it exits. There is no need to detach it to run alongside other tasks.

Install once. Register every task you want monitored, using a unique name per schedule even when two schedules invoke the same command. Definitions alone do not schedule anything. Because the framework cannot enumerate tasks publicly, sync cannot prove that each definition was attached to a native task; an unattached definition eventually becomes late.

The cron expression is minute-resolution and UTC. The monitor follows the scheduler's union semantics when both day-of-month and day-of-week are restricted. Do not override the expression after registration. Event handling rejects expression drift, but the framework does not include sub-minute repeat metadata or explicit-name identity in events.
