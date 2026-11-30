---
title: Installation
weight: 3
---

Requires Rust 1.99 or newer and the real `laravel-rust =0.1.0`. This private crate cannot be published to a registry.

```toml
[dependencies]
spatie-laravel-schedule-monitor = { path = "../laravel-schedule-monitor-rust", default-features = false, features = ["database-mysql"] }
```

The library target remains `spatie_schedule_monitor`; Rust imports do not include `laravel`.

Enable `database-mysql`, `database-postgres`, or `database-sqlite` to match the application. SQLite is enabled by default for local testing. The package uses the framework's default database connection, query builder, schema API, transaction context and application clock.

Run `monitor.migrate()` within the application context as part of a database migration. If the default table names are already in use by another schema, configure `.table_names(tasks, logs)?` before cloning or installing the monitor. See [table names](usage.md#table-names). Install the monitor's listeners and commands, then run `schedule-monitor:sync`. Configure the host to invoke the native `schedule:run` command. This package does not start its own scheduler or worker.

Use a shared lock-capable cache and `without_overlapping()` when multiple runners can execute the same task. An in-memory cache only coordinates one process. Ensure the host allows long-running scheduler invocations; a 45-minute grace period does not extend a host's process timeout.
