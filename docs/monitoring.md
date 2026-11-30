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

After local sync, bind an already authorized ping URL with `monitor.set_ping_url(name, Some(url)).await`. Read secrets from the application's environment, not source code. `None` disables future delivery and clears pending pings for that task. Scheduler listeners write pending pings in the same transaction as the event log; they never perform HTTP requests.

`OhDear::new(api_url, token)` creates a client with a ten-second request timeout and redirects disabled. Calling `client.sync(monitor_id, &monitor).await` replaces that remote monitor's cron checks and saves returned ping URLs. **This changes the external monitor and may remove checks. It requires explicit authorization for that monitor.** The ordinary `schedule-monitor:sync` command is local only.

Run `client.flush_pings(&monitor, limit).await` in a separate application-context command or worker to deliver oldest-first pings from that monitor's configured tables. Finished pings include runtime seconds and exit code; failed pings include the framework failure message. Starting pings are off by default; enable them with `monitor.send_starting_ping(true)` before installing the monitor. Output and memory data are not collected.

Delivery is at-least-once and requires one consumer. A network failure leaves the ping pending and returns an error; the caller decides when to retry. Pings older than ten minutes expire rather than reporting stale runs. There is no automatic retry loop or hidden network traffic during scheduled commands. The client redacts URLs and API tokens from its Debug output and HTTP errors. Failure messages can contain application data; protect access to the monitor database and only enable delivery to trusted endpoints.

Local HTTP contract tests cover provisioning, successful and failing ping payloads, retry retention and expiry. They do not validate credentials, production connectivity, or service-side behavior against a live Oh Dear monitor.
