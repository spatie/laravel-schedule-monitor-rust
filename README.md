# Monitor scheduled tasks

[![Tests](https://img.shields.io/github/actions/workflow/status/spatie/laravel-schedule-monitor-rust/ci.yml?branch=main&style=flat-square)](https://github.com/spatie/laravel-schedule-monitor-rust/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT-blue.svg?style=flat-square)](https://github.com/spatie/laravel-schedule-monitor-rust/blob/main/LICENSE.md)

Record starts, successful completions, failures, skips and runtimes from the native scheduler. Store history in the application's database, check completion deadlines, and optionally deliver Oh Dear pings through a durable outbox.

This package is private and has `publish = false`. Do not publish its docs or integration details without approval.

## Support us

We invest a lot of resources into creating [best in class open source packages](https://spatie.be/open-source). You can support us by [buying one of our paid products](https://spatie.be/open-source/support-us).

We highly appreciate you sending us a postcard from your hometown, mentioning which of our package(s) you are using. You'll find our address on [our contact page](https://spatie.be/about-us). We publish all received postcards on [our virtual postcard wall](https://spatie.be/open-source/postcards).

## Installation

Requires Rust 1.99 or newer and `laravel-rust =0.1.0`. Use a path dependency from a neighboring application:

```toml
[dependencies]
spatie-schedule-monitor = { path = "../laravel-schedule-monitor-rust", default-features = false, features = ["database-mysql"] }
```

## Usage

```rust
# fn main() -> Result<(), spatie_schedule_monitor::RegistrationError> {
use laravel::schedule::Schedule;
use spatie_schedule_monitor::{MonitoredTask, ScheduleMonitor};

let monitor = ScheduleMonitor::new([
    MonitoredTask::new("search-crawl", "0 2 * * 1")?.grace_minutes(45),
])?;

let mut schedule = Schedule::default();
monitor.register("search-crawl", schedule.command("site-search:crawl --sync"))?
    .without_overlapping();
# assert_eq!(monitor.cron_checks()[0].grace_time_in_minutes, 45);
# Ok(())
# }
```

Call `monitor.clone().install(builder)` to register listeners and commands, and use `monitor.register` inside the application's `with_schedule` callback. Run `migrate()` in a database migration, then `schedule-monitor:sync` before the first scheduler invocation. See the [usage guide](docs/usage.md) for an executable application example.

The scheduler runs UTC schedules and waits for concurrent tasks to finish. A Monday `02:00` task has a `02:45` completion deadline with the settings above. It becomes late strictly after that deadline. A failure stays failed until a later success, and skipping a run never counts as success.

## Operational boundaries

- Registration is explicit because the framework has no public schedule enumeration API. Tasks absent from the registry are ignored. Do not change a registered task's name or frequency afterwards, or add sub-minute repeats.
- UTC is the only scheduler timezone. `timezone("Europe/Brussels")` returns an error rather than promising a schedule the framework cannot run. UTC times correspond to different Brussels wall times across daylight-saving transitions.
- Native commands measure execution; queued tasks measure dispatch only. Worker completion needs separate queue monitoring.
- `schedule:run` must remain alive for a long-running command. A host that kills it early cannot be fixed with a monitor or a background flag. There is no detached-background completion event in this framework version.
- Overlapping invocations of the same task have no framework run ID. Use `without_overlapping()` and a shared lock-capable cache across runners. Task state describes the latest observed events, not independently correlated overlapping runs.
- Listener/database failures make `schedule:run` fail but do not stop the native task from executing. Treat monitor storage errors as operational failures.

## Commands

`schedule-monitor:sync [--keep-old]` synchronizes local definitions, preserving history for retained tasks. Without `--keep-old`, removed definitions and their logs are deleted. It never changes an external monitor.

`schedule-monitor:list` writes JSON health. `schedule-monitor:verify` exits with status 1 for failed or late tasks, or unsynchronized definitions. `schedule-monitor:prune [--days 30]` deletes logs strictly older than the retention period, keeping task health and pending pings.

Oh Dear provisioning and delivery are explicit API operations. See [monitoring and Oh Dear](docs/monitoring.md). Nothing sends HTTP requests merely because the package is installed.

## Testing

```sh
cargo test --locked --all-targets --all-features
cargo test --locked --doc --all-features
```

See [all quality checks](https://github.com/spatie/laravel-schedule-monitor-rust/blob/main/docs/testing.md). The README and Markdown guides are tested by rustdoc, including setup on hidden `# ` lines.

## Changelog

See [CHANGELOG.md](https://github.com/spatie/laravel-schedule-monitor-rust/blob/main/CHANGELOG.md).

## Contributing

See [CONTRIBUTING.md](https://github.com/spatie/laravel-schedule-monitor-rust/blob/main/CONTRIBUTING.md) and the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/).

Using an AI coding agent? Load Apollo's [rust-best-practices skill](https://github.com/apollographql/skills/tree/main/skills/rust-best-practices) when writing or reviewing code in this package.

## Security Vulnerabilities

Report vulnerabilities privately using the instructions in [SECURITY.md](https://github.com/spatie/laravel-schedule-monitor-rust/blob/main/SECURITY.md).

## Credits

- [Freek Van der Herten](https://github.com/freekmurze)
- [Spatie's schedule monitor](https://github.com/spatie/laravel-schedule-monitor)
- [All contributors](https://github.com/spatie/laravel-schedule-monitor-rust/graphs/contributors)

## License

The MIT License (MIT). See [LICENSE.md](https://github.com/spatie/laravel-schedule-monitor-rust/blob/main/LICENSE.md).
