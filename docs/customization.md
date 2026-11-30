---
title: Customization
weight: 6
---

## Providers and configuration

The package-tools provider installs native services, console commands and scheduler listeners. Use either `monitor.install(builder)` or `providers.add(service_provider(monitor))`, not both. Application configuration and service bindings run after provider defaults, so they can replace typed settings and the `ScheduleMonitor` or `OhDear` instances.

```rust
use laravel::{Application, config::Env};
use spatie_schedule_monitor::{Config, MonitoredTask, ScheduleMonitor, service_provider};

# fn main() -> Result<(), spatie_schedule_monitor::RegistrationError> {
let monitor = ScheduleMonitor::new([MonitoredTask::new("cleanup", "0 2 * * *")?])?;
let app = Application::configure()
    .replace_env(Env::default())
    .with_providers(move |providers| {
        providers.add(service_provider(monitor));
    })
    .with_config(|config, _| {
        config.set(Config {
            retention_days: 7,
            ping_queue: Some("monitoring".into()),
            ..Default::default()
        });
    })
    .create();
# laravel::testing::__run(app.scope(async || {
#     assert_eq!(laravel::config().section::<Config>().retention_days, 7);
#     assert_eq!(laravel::resolve::<ScheduleMonitor>().await?.definitions().count(), 1);
#     Ok::<_, laravel::Error>(())
# })).unwrap();
# Ok(())
# }
```

`Config` also controls `ping_attempts`, `retry_delay` and `ping_lifetime`. Its queue name selects dispatch placement; it does not start a worker or select a queue connection. Set the native application's queue connection separately. Task names, cron expressions, timezones and grace periods belong to the explicit task definitions, not a second configuration registry.

## Native jobs

Use `.queue_pings()` for the built-in job, or supply a factory for your native job type. Its options, middleware and injected services are ordinary framework APIs. The persisted log identifier selects one outbox entry, so different queued jobs do not each flush the entire outbox.

```rust
use laravel::{container::Inject, queue::Queueable};
use spatie_schedule_monitor::{MonitoredTask, OhDear, ScheduleMonitor};

#[derive(Clone, Debug, Queueable)]
struct PingMonitor { log_id: i64 }

#[laravel::queue::job(name = "app.ping-monitor", tries = 5, backoff = 30.seconds())]
impl PingMonitor {
    async fn handle(self, client: Inject<OhDear>, monitor: Inject<ScheduleMonitor>) -> laravel::Result<()> {
        client.ping(&monitor, self.log_id).await?;
        Ok(())
    }
}

# fn main() -> Result<(), spatie_schedule_monitor::RegistrationError> {
let monitor = ScheduleMonitor::new([MonitoredTask::new("cleanup", "0 2 * * *")?])?
    .ping_job(|log_id| PingMonitor { log_id });
# assert_eq!(monitor.definitions().count(), 1);
# assert_eq!(<PingMonitor as laravel::queue::Job>::options().tries, Some(5));
# Ok(())
# }
```

Bind the HTTP client and configure a non-sync native queue before opting in. A custom queue name in `Config` overrides the job type's default queue. The job still uses its own retry/timeout options. Neither provider registration nor the example above dispatches a job or contacts a monitor.

## Task and log models

Select an application-owned `MonitorStore` with `.store(application_store)` before cloning or installation. Every monitor operation enters this contract, including migrations, sync, health reads, event persistence, pruning, remote bindings and delivery acknowledgements. The default `DatabaseStore` uses the framework query builder, database transactions and the selected table names. It does not pretend to run ORM model hooks around bulk queries.

Override `record` to create your native log model and update your native task model in one transaction. Native `#[model(hooks)]`, `Draft`, `Changes`, model connections and mapped columns remain available. Return the persisted log identifier for queued delivery. A task's log and health update must commit together. Preserve the distinction between success, failure, start and skip; a new start or skipped execution must not erase a failure or advance the last successful completion.

The [executed custom-model example](https://github.com/spatie/laravel-schedule-monitor-rust/blob/main/tests/scheduler.rs) uses application `#[model]` types for the actual task/log rows. Their native create/update hooks change persisted values during real successful and failing scheduled commands. It maps an epoch-millisecond log column with `#[column("created_at")] event_at: i64` so the ORM does not treat it as an automatic `Timestamp` field.

Default trait methods delegate to `DatabaseStore`. This supports a focused write policy when the same schema/read contract remains valid. If you replace tables, model connections or query scopes, implement the corresponding reads, sync, pruning and outbox methods together. A custom store owns that mapping; `.table_names(...)` configures the default database store, not arbitrary application models. The monitor passes its explicit `definitions()` to custom sync implementations through the monitor argument.
