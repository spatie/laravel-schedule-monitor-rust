---
title: Installation
weight: 3
---

Requires Rust 1.99 or newer and `laravel-rust =0.1.0`. This crate has `publish = false` and is not available on crates.io.

```toml
[dependencies]
spatie-laravel-schedule-monitor = { path = "../laravel-schedule-monitor-rust", default-features = false, features = ["database-mysql"] }
```

The library target remains `spatie_schedule_monitor`; Rust imports do not include `laravel`.

Enable `database-mysql`, `database-postgres`, or `database-sqlite` to match the application. SQLite is enabled by default for local testing. The package uses the framework's default database connection, query builder, schema API, transaction context and application clock.

Run `monitor.migrate()` within the application context as part of a database migration. It also adds missing nullable output and delivery-metadata columns to an existing native monitor schema. If another schema owns the default table names, configure `.table_names(tasks, logs)?` before cloning or installing the monitor. See [table names](usage.md#table-names). Register `service_provider(monitor)` with the application's native provider list, or use `monitor.install(builder)`. The package-tools provider registers listeners, commands and a typed `Config` section; it never migrates, synchronizes or schedules tasks during boot. Then run `schedule-monitor:sync` and configure the host to invoke native `schedule:run`. This package does not start its own scheduler or worker.

Use a shared lock-capable cache and `without_overlapping()` when multiple runners can execute the same task. An in-memory cache only coordinates one process. Ensure the host allows long-running scheduler invocations; a 45-minute grace period does not extend a host's process timeout.
