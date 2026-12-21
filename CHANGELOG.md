# Changelog

All notable changes to `spatie-laravel-schedule-monitor` will be documented in this file.

## 0.1.8 - 2026-12-21

- Support Package Tools 0.1.10's typed providers and Laravel Rust 0.4. Package Tools 0.1.10 requires Laravel Rust 0.3, which is now the minimum supported framework version.
- Add `status(name, timestamp)` to read a synchronized task's health while another task awaits sync. Bulk status reads and verification still require every task to be synchronized. Thanks to @datlechin for #19 and the reports in #18 and #20.
- Refresh dependencies and test Laravel Rust 0.3, 0.4 and the latest release.
- Release with the approved exception for the known Windows stack overflow in [laravel/rust-framework#1278](https://github.com/laravel/rust-framework/issues/1278). The fix in [#1311](https://github.com/laravel/rust-framework/pull/1311) has merged but is not yet released. Tests remain enabled with unchanged stack sizes.

## 0.1.7 - 2026-12-09

- Support Laravel Rust 0.3's native database API while retaining Laravel Rust 0.1 compatibility.
- Refresh locked dependencies and test the supported minimum, 0.3 and latest framework releases.

## 0.1.6 - 2026-12-07

- Update cronexpr to 2.0, retaining timezone-aware scheduling, DST handling and day-field union semantics.

## 0.1.4

- Retry event persistence transactions after transient database lock failures, keeping task state and history atomic without rerunning scheduled tasks.
- Surface reported application errors in scheduler tests and cover recovery from an actual SQLite busy timeout.

## 0.1.3

- Allow Laravel Rust and package-tools releases below 1.0 while retaining the existing minimum versions.
- Add lowest/latest Laravel Rust compatibility checks and refresh the yanked pin-project-lite lockfile dependency.

## Unreleased

## 0.1.2

- Preserve Laravel's generated application key and testing defaults instead of replacing the test environment.
- Document native test setup and use Package Tools 0.1.2 without changing model, store, ping-job or task overrides.

## 0.1.1

- Stop enabling SQLite by default. Applications select their database driver; SQLite remains a development-only dependency for tests.
- Check isolated MySQL and PostgreSQL consumer builds separately from SQLite integration tests.

## 0.1.0

- Split task registration, monitor operations, health and errors into focused modules without changing import paths.
- Return typed `OhDearError` values from client construction and ping endpoint configuration. Distinguish unsynchronized tasks, expression drift, schema conflicts and remote opt-out with `RegistrationError` variants.
- Enforce selected pedantic Clippy checks and run the list-based setup and command guides as doctests.
- Record concurrent task events safely with multiple SQLite connections by acquiring the transaction's write lock before reading task state.
- Interpret IANA-local schedules through permanently registered native task gates, sharing timezone-aware occurrences with monitor deadlines. Skip nonexistent local minutes, expect both repeated minutes, and use elapsed-time grace.
- Name the Cargo package `spatie-laravel-schedule-monitor`, retaining the `spatie_schedule_monitor` library import.
- Add native scheduler event integration, persistent task health and runtime logs, UTC completion deadlines, local synchronization and pruning commands, and explicit Oh Dear provisioning and durable ping delivery.
- Require Rust 1.99 and `laravel-rust =0.1.0`; keep the crate private and non-publishable.
