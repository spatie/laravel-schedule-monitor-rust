# Monitor scheduled tasks

[![Tests](https://img.shields.io/github/actions/workflow/status/spatie/laravel-schedule-monitor-rust/ci.yml?branch=main&style=flat-square)](https://github.com/spatie/laravel-schedule-monitor-rust/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT-blue.svg?style=flat-square)](https://github.com/spatie/laravel-schedule-monitor-rust/blob/main/LICENSE.md)

Record starts, successful completions, failures, skips and runtimes from the native scheduler. Store history in the application's database, check completion deadlines, and optionally deliver Oh Dear pings through a durable outbox.

This package has `publish = false` and is not available on crates.io.

## Support us

We invest a lot of resources into creating [best in class open source packages](https://spatie.be/open-source). You can support us by [buying one of our paid products](https://spatie.be/open-source/support-us).

We highly appreciate you sending us a postcard from your hometown, mentioning which of our package(s) you are using. You'll find our address on [our contact page](https://spatie.be/about-us). We publish all received postcards on [our virtual postcard wall](https://spatie.be/open-source/postcards).

## Installation

Requires Rust 1.99 or newer and `laravel-rust =0.1.0`. Use a path dependency from a neighboring application:

```toml
[dependencies]
spatie-laravel-schedule-monitor = { path = "../laravel-schedule-monitor-rust", default-features = false, features = ["database-mysql"] }
```

The library import remains `spatie_schedule_monitor`.

## Usage

```rust
# fn main() -> Result<(), spatie_schedule_monitor::RegistrationError> {
use laravel::schedule::Schedule;
use spatie_schedule_monitor::{MonitoredTask, ScheduleMonitor};

let monitor = ScheduleMonitor::new([
    MonitoredTask::new("search-crawl", "0 2 * * 1")?
        .timezone("Europe/Brussels")?
        .grace_minutes(45),
])?;

let mut schedule = Schedule::default();
monitor.register("search-crawl", schedule.command("site-search:crawl --sync"))?
    .without_overlapping();
# assert_eq!(monitor.cron_checks()[0].grace_time_in_minutes, 45);
# Ok(())
# }
```

Call `monitor.clone().install(builder)` or register `service_provider(monitor)` with the native provider list. The provider uses `spatie-laravel-package-tools` for typed configuration, listeners and commands. Inside `with_schedule`, call `register` on a validated `MonitoredTask` cloned into the monitor, or use the fallible `monitor.register` lookup. Run `monitor.migrate()` in a database migration, then `schedule-monitor:sync` before the first scheduler invocation. If another schema owns the default tables, choose unused names with `.table_names(tasks, logs)?` before cloning or installing. All default storage operations share those names. See the [usage guide](docs/usage.md) for an executable application example.

The scheduler waits for concurrent tasks to finish. The task above runs at Monday `02:00` Brussels time, with a deadline 45 elapsed minutes later. It becomes late strictly after that deadline. A failure stays failed until a later success, and skipping a run never counts as success.

## Operational boundaries

- Registration is explicit because the framework has no public schedule enumeration API. Tasks absent from the registry are ignored. Do not change a registered task's name or frequency afterwards, or add sub-minute repeats.
- UTC remains the default. For other IANA timezones, registration keeps a native every-minute task with a `when` predicate from the same local cron used for deadlines. No application predicates, fixed UTC shifts or second scheduler are needed. Missing local minutes are skipped; repeated local minutes run twice. See [timezone behavior](docs/usage.md#timezones).
- Native commands measure execution; queued tasks measure dispatch only. Worker completion needs separate queue monitoring.
- `schedule:run` must remain alive for a long-running command. A host that kills it early cannot be fixed with a monitor or a background flag. There is no detached-background completion event in this framework version.
- Overlapping invocations of the same task have no framework run ID. Use `without_overlapping()` and a shared lock-capable cache across runners. Task state describes the latest observed events, not independently correlated overlapping runs.
- Listener/database failures make `schedule:run` fail but do not stop the native task from executing. Treat monitor storage errors as operational failures.

## Commands

`schedule-monitor:sync [--keep-old]` synchronizes local definitions, preserving history for retained tasks. Without `--keep-old`, removed definitions and their logs are deleted. Remote synchronization requires the explicit `--oh-dear <monitor-id>` option. With `--keep-old`, it registers missing checks without replacing remote ones; without it, it replaces that remote monitor's checks.

`schedule-monitor:list` writes JSON health. `schedule-monitor:verify` exits with status 1 for failed or late tasks, or unsynchronized definitions. Its optional `--oh-dear <monitor-id>` also verifies remote credentials and connectivity with a GET. `schedule-monitor:prune [--days <days>]` deletes logs strictly older than the configured retention period, defaulting to 30 days, while keeping task health and pending pings.

Oh Dear provisioning and delivery require explicit opt-in. Use `.queue_pings()` for native queued delivery or `.ping_job(factory)` for an application job with its own options. Use `.store(application_store)` to replace task/log persistence with custom native models. See [monitoring and Oh Dear](docs/monitoring.md) and [customization](docs/customization.md). Nothing sends HTTP requests merely because the package is installed.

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
