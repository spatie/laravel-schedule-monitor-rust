---
title: Registering application commands
weight: 7
---

- Register the command with the application's console before scheduling it.
- Give each schedule a unique monitor name, even when several schedules run the same command.
- Attach the validated definition inside `with_schedule`, then add native hooks and locks.

This example executes a console command through the scheduler and checks its history:

```rust
use laravel::{Application, config::{Env, database::ConnectionConfig}, console::clap};
use laravel::testing::MakesConsoleRequests;
use spatie_schedule_monitor::{MonitoredTask, ScheduleMonitor};

#[derive(clap::Parser)]
#[command(name = "app:cleanup")]
struct Cleanup;

#[laravel::console::command]
impl Cleanup {
    async fn handle(self) -> u8 { 0 }
}

# laravel::testing::__run(async {
let cleanup = MonitoredTask::new("cleanup", "0 2 * * *")?
    .timezone("Europe/Brussels")?
    .grace_minutes(10);
let monitor = ScheduleMonitor::new([cleanup.clone()])?;
let app = monitor.clone().install(
    Application::configure()
        .replace_env(Env::default())
        .with_config(|config, _| {
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.add_connection("monitor", connection);
            config.database.default = "monitor".into();
        })
        .with_commands(|commands, _| { commands.add::<Cleanup>(); })
        .with_schedule(move |schedule, _| {
            cleanup.register(schedule.command("app:cleanup"))
                .without_overlapping();
        })
).create();
app.travel_to("2026-11-30T01:00:00Z".parse::<laravel::time::Timestamp>()?);
app.scope(async || monitor.migrate().await).await?;
app.command("schedule-monitor:sync").await.assert_successful();
app.command("schedule:run").await.assert_successful();
app.scope(async || {
    let logs = monitor.logs("cleanup").await?;
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[1].kind, "finished");
    assert_eq!(logs[1].exit_code, Some(0));
    Ok::<_, laravel::Error>(())
}).await?;
# Ok::<_, laravel::Error>(())
# }).unwrap();
```

- Keep optional definitions under the same condition as their native registration.
- Use `schedule.job(job)` when monitoring queue dispatch, not worker completion.
- Use `schedule-monitor:prune --days 30` to prune monitor logs. Application model pruning is separate.
- Commands run concurrently unless configured otherwise. The scheduler waits for completion; there is no need to detach a long-running command.
- Set grace for expected runtime, and check the host's process timeout independently.
- See [timezones](usage.md#timezones) for local schedules, DST gaps and repeated minutes.
