---
title: Monitoring and Oh Dear
weight: 5
---

## Completion deadlines

Monitoring begins at the UTC minute in which a definition is first synchronized. Sync preserves that baseline and its health history. A task is late strictly after its first expected successful completion plus grace. Missing another period does not clear an earlier missed deadline. A success advances the expected run to the first occurrence after that completion. A failed task stays failed until a later success, even if another run starts.

`statuses(timestamp)` takes an explicit instant. `schedule-monitor:verify` uses the application's current clock. This allows deterministic checks without waiting for a real cron tick. A fast success and failure can share a timestamp; the last persisted terminal event determines failure recovery.

The native scheduler emits both finished and failed events for failed executions. The monitor logs failures only from the failed event, avoiding duplicate terminal logs. A constraint or lock failure can emit a failed event without a start. Skipped runs have their own log and do not satisfy completion deadlines. Non-UTC carrier minutes outside the local cron are not scheduled occurrences and create no monitor logs or deadlines. See [timezones](usage.md#timezones) for gap/fold behavior.

`schedule-monitor:prune --days 30` retains the exact 30-day boundary and pending network pings. Health timestamps remain after log pruning. Expire pending pings by running the outbox consumer before pruning if it has been offline for a long time.

## Oh Dear

`monitor.cron_checks()` returns the remote registration payload without making a request. A weekly crawl can keep its 45-minute grace:

```rust
# fn main() -> Result<(), spatie_schedule_monitor::RegistrationError> {
use spatie_schedule_monitor::{MonitoredTask, ScheduleMonitor};

let monitor = ScheduleMonitor::new([
    MonitoredTask::new("search-crawl", "0 2 * * 1")?
        .timezone("Europe/Brussels")?
        .grace_minutes(45),
])?;
let checks = monitor.cron_checks();
assert_eq!(checks[0].grace_time_in_minutes, 45);
assert_eq!(checks[0].server_timezone, "Europe/Brussels");
# Ok(())
# }
```

After local sync, bind an already authorized ping URL with `monitor.set_ping_url(name, Some(url)).await`. Read secrets from the application's environment, not source code. `None` disables future delivery and clears pending pings for that task. `.monitor_at_oh_dear(false)` excludes a definition from remote registration while keeping local health and history. Local sync clears an excluded task's old URL and pending pings.

`OhDear::new(api_url, token)` uses the native HTTP client with a ten-second request timeout, redirects disabled and transport retries disabled. Framework HTTP fakes apply. Calling `client.sync(monitor_id, &monitor).await` replaces that remote monitor's cron checks and saves returned ping URLs. **This changes the external monitor and may remove checks. It requires explicit authorization for that monitor.** `client.register_missing(monitor_id, &monitor)` creates only checks without a persisted local registration time, without replacing remote entries. Each successful registration is saved before continuing. A remote success followed by a local storage failure can require manual reconciliation; remote writes are not automatically retried.

`client.verify(monitor_id)` verifies credentials and monitor connectivity with a GET. The console equivalents are `schedule-monitor:sync --oh-dear <id> [--keep-old]` and `schedule-monitor:verify --oh-dear <id>`. Without that option, both commands remain local. Register the client with `.oh_dear(client)` before installing the monitor, or bind `OhDear` in the native container. A custom ping root can be configured with `client.ping_endpoint(url)?`; sync then appends each returned check UUID. The API token is never sent to ping endpoints.

## Queued delivery

Listeners persist pending pings in the same transaction as their event logs. No delivery is enabled by installation. Choose `.queue_pings()` to dispatch a native `PingOhDearJob` per pending entry, or `.ping_job(factory)` to dispatch an application-defined native job. See [customization](customization.md). Configure a non-sync queue connection and run its native worker; a sync connection performs the opted-in network work inline.

Alternatively, leave automatic jobs off and run `client.flush_pings(&monitor, limit).await` in an application-context command to deliver oldest-first entries. Do not run manual flushing alongside queued delivery. Delivery is at-least-once; a crash after HTTP success but before acknowledgement can resend a ping. A queue dispatch failure leaves the durable pending entry intact for explicit recovery.

Each delivery pass attempts a ping three times by default, waiting ten seconds between attempts. The typed `Config` section controls attempts, delay and the ten-minute event lifetime. Entries older than that lifetime expire without HTTP requests; retrying does not renew their lifetime. A failed pass returns an error, retains the pending entry and dispatches native `OhDearPingFailed` with the log, attempt count and status. The default native job allows three queue attempts with ten-second backoff; replace the job to change those options. `OhDear::ping(&monitor, log_id)` delivers one pending entry and safely ignores missing or already acknowledged entries.

Finished pings include runtime seconds and exit code. Starting pings are off by default; enable `.send_starting_ping(true)` before installation. When enabled, finished pings omit runtime so the remote service uses its start/finish timestamps. Failed pings include the native failure message. Local `tasks()` exposes registration and last successful ping timestamps. Captured output is local only. The package does not measure memory.

Returned `OhDearError` values and client Debug output omit URLs, tokens and response bodies. The native HTTP client's own tracing and application log messages need normal access controls. Failure messages and opt-in output can contain application data; protect the database and deliver only to trusted endpoints. Detailed connection/response dumps are deliberately not logged by this package.

Local HTTP contract tests cover provisioning, successful and failing ping payloads, retry retention and expiry. They do not validate credentials, production connectivity, or service-side behavior against a live Oh Dear monitor.
