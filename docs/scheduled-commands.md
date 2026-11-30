---
title: Registering application commands
weight: 6
---

Use a stable monitor name for each application command. Keep optional task definitions under the same condition as the corresponding native task registration.

For the blog schedule, these definitions preserve the configured grace periods. This only constructs monitor metadata; it runs no commands:

```rust
# fn main() -> Result<(), spatie_schedule_monitor::RegistrationError> {
use spatie_schedule_monitor::{MonitoredTask, ScheduleMonitor};

let cloud = true;
let assets_on_object_storage = true;
let mut tasks = vec![
    MonitoredTask::new("health", "*/10 * * * *")?,
    MonitoredTask::new("publish-posts", "*/10 * * * *")?,
    MonitoredTask::new("clear-response-cache", "0 0 * * *")?,
    MonitoredTask::new("backup-clean", "0 1 * * *")?,
    MonitoredTask::new("backup-run", "0 3 * * *")?,
    MonitoredTask::new("search-crawl", "0 2 * * 1")?
        .grace_minutes(if cloud { 45 } else { 10 }),
    MonitoredTask::new("prune", "0 0 * * *")?.grace_minutes(10),
    MonitoredTask::new("popular-posts", "0 4,16 * * *")?,
    MonitoredTask::new("newsletter-sync", "0 * * * *")?.grace_minutes(10),
];
if assets_on_object_storage {
    tasks.push(MonitoredTask::new("backup-assets", "30 3 * * *")?.grace_minutes(30));
}
let tasks = tasks.into_iter()
    .map(|task| task.timezone("Europe/Brussels"))
    .collect::<Result<Vec<_>, _>>()?;
let monitor = ScheduleMonitor::new(tasks)?;
# assert_eq!(monitor.cron_checks().len(), 10);
# assert_eq!(monitor.cron_checks().iter().find(|task| task.name == "search-crawl").unwrap().grace_time_in_minutes, 45);
# assert!(monitor.cron_checks().iter().all(|task| task.server_timezone == "Europe/Brussels"));
# Ok(())
# }
```

Inside `with_schedule`, call `monitor.register(name, schedule.command(command_line))` for each command. The real command implementations must be registered with the application's console. Retain the response-cache command's native completion hook that dispatches an edge-cache purge. Register popular-post fetching with `schedule.job(job)` if only queue dispatch should be monitored.

The Cloud search crawl uses a synchronous command such as `site-search:crawl --sync`, with `without_overlapping()` and 45 minutes of grace. Native scheduled commands run concurrently, and `schedule:run` waits for their completion. There is no `run_in_background` method or detached completion event to emulate. Check the hosting platform's actual scheduler process timeout before relying on a 25-minute crawl.

Pruning monitor history is `schedule-monitor:prune --days 30`. If the application also prunes login attempts, compose both operations in its pruning command or register two native tasks. Do not assume the monitor registers an application's model-pruning implementation.

Every expression above is Brussels wall time. The Monday `02:00` crawl is due at `01:00Z` in winter and `00:00Z` in summer, with 45 elapsed minutes of grace on Cloud. Keep native tasks registered once; the monitor installs their execution gates and calculates deadlines from these same local definitions. See [timezone behavior](usage.md#timezones) for DST gap/fold rules and native scheduling limits. These examples run no application commands and activate no scheduler.
