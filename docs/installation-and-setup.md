---
title: Installation
weight: 3
---

- Use Rust 1.99 or newer and `laravel-rust >=0.3.0, <1.0`. Package Tools 0.1.10's typed provider API requires Laravel Rust 0.3 or newer.
- Install version 0.1.8 from crates.io.
- Add the dependency, selecting your application's database driver:

```toml
[dependencies]
spatie-laravel-schedule-monitor = { version = "0.1.8", features = ["database-mysql"] }
```

- Import the library as `spatie_schedule_monitor`.
- Enable `database-mysql`, `database-postgres`, or `database-sqlite` here or on your application's `laravel-rust` dependency. No driver is enabled by default. SQLite is a development dependency for this repository's tests only. Storage uses the framework's default connection and application clock.
- When upgrading from 0.1.0 to 0.1.1, SQLite applications must enable `database-sqlite` explicitly. Existing model, log-store, ping-job and native task customization points are unchanged.

## Set up the monitor

1. Define your tasks and attach each definition to a native task. Follow the runnable [usage example](usage.md).
2. If another schema owns the default table names, select unused [table names](usage.md#table-names) before cloning or installing the monitor. Prefixes such as `rust_` are supported.
3. Install once with `monitor.install(builder)` or `providers.add(service_provider(monitor))`. The package-tools provider registers listeners, commands and typed `Config` defaults. It does not migrate or schedule work during boot.
4. Run `monitor.migrate()` in an application-context database migration. It creates missing tables and adds nullable package columns to an existing monitor schema. It rejects incompatible tables without converting or dropping them.
5. Run `schedule-monitor:sync`, then configure the host to invoke native `schedule:run` every minute. This package does not start a scheduler or worker.

## Configure the host

- Use `without_overlapping()` with a shared lock-capable cache when multiple runners can execute the same task. An in-memory cache only coordinates one process.
- Allow long-running scheduler invocations. A 45-minute grace period does not extend the host's process timeout.
