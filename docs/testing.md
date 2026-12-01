---
title: Testing
weight: 5
---

Build integration-test applications with `Application::configure().for_testing(root)`. Add any environment overrides with `with_envs`; calling `replace_env` afterward discards the generated application key and testing defaults. Database and queue settings can still be changed through `with_config`.

1. Run formatting, strict Clippy, tests and rustdoc from the package directory:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
cargo test --locked --doc --all-features
cargo doc --locked --no-deps --all-features
```

- Set `RUSTDOCFLAGS` to `-D warnings` for documentation checks. In POSIX shells, prefix commands with `RUSTDOCFLAGS='-D warnings'`. In PowerShell, set `$env:RUSTDOCFLAGS = '-D warnings'` first.
- Clippy includes selected pedantic checks for error documentation, ownership, numeric conversion and allocation. It does not impose a line limit on readable integration scenarios or schema declarations.
- README.md and every Markdown guide run as doctests. Rustdoc hides `# ` setup lines but compiles and executes them. Examples assert their results.

2. Verify the local archive using the published dependencies:

```sh
cargo package --locked --allow-dirty --features database-sqlite
```

- This compiles the extracted archive without publishing it, using registry dependencies without a Git patch. The explicit driver is required for Laravel 0.1.0's package verification build; it does not change the package's empty default features.

3. Check the minimum supported Rust version:

```sh
rustup toolchain install 1.99.0 --profile minimal
cargo +1.99.0 test --locked --all-targets --all-features
cargo +1.99.0 test --locked --doc --all-features
```

4. Check security advisories:

```sh
cargo install cargo-audit --locked
cargo audit
```

- CI runs stable checks on Linux, macOS and Windows, plus MSRV and audit checks on Linux.
- Security auditing requires access to the RustSec advisory database.

## Database isolation

- The ordinary suite uses file-backed SQLite, including incompatible-table sentinels and configured-table Oh Dear loopback requests.
- SQLite is enabled in development dependencies only. CI compiles isolated MySQL-only and PostgreSQL-only consumers and rejects SQLite in their dependency trees, so test feature unification cannot hide a forced backend. The ordinary tests cover SQLite.
- Laravel 0.1.0's database crate requires at least one concrete driver to compile. A backend-neutral dependency graph is supported, but applications must choose a driver. A zero-driver build currently fails in upstream database code.
- The MySQL CI job uses MySQL 8.4. It checks that migration, sync, successful and failing commands, health reads and pruning preserve original source tables and sentinel rows.

To run that test locally, set `SCHEDULE_MONITOR_TEST_DATABASE_URL` to a new empty disposable database, then run:

```sh
cargo test --locked --all-features --test scheduler isolated_mysql_storage_preserves_original_source_ddl_and_rows -- --ignored --exact
```

- Use `mysql://` for MySQL or `mariadb://` for MariaDB so the framework selects the correct grammar.
- The test refuses an existing source table and leaves fixture tables behind. Use only a new, disposable database.
- It does not drop tables or run application backups, crawls or external monitor calls.
- The ordinary suite ignores this test because it needs a database service. CI invokes it separately.
