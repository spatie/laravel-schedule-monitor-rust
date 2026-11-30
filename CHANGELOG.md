# Changelog

All notable changes to `spatie-laravel-schedule-monitor` will be documented in this file.

## Unreleased

- Interpret IANA-local schedules through permanently registered native task gates, sharing timezone-aware occurrences with monitor deadlines. Skip nonexistent local minutes, expect both repeated minutes, and use elapsed-time grace.
- Name the Cargo package `spatie-laravel-schedule-monitor`, retaining the `spatie_schedule_monitor` library import.
- Add native scheduler event integration, persistent task health and runtime logs, UTC completion deadlines, local synchronization and pruning commands, and explicit Oh Dear provisioning and durable ping delivery.
- Require Rust 1.99 and `laravel-rust =0.1.0`; keep the crate private and non-publishable.
