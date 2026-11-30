---
title: Testing
weight: 5
---

Run these checks from the package directory:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
cargo test --locked --doc --all-features
cargo doc --locked --no-deps --all-features
```

Set `RUSTDOCFLAGS` to `-D warnings` when running the documentation commands. In POSIX shells, prefix each command with `RUSTDOCFLAGS='-D warnings'`. In PowerShell, first run `$env:RUSTDOCFLAGS = '-D warnings'`.

README.md and all Markdown pages in docs/ participate in rustdoc tests. Setup lines prefixed with `# ` compile and execute but are hidden in rendered rustdoc. Assertions check the examples' results.

This package and its native package-tools dependency are unpublished. Cargo strips Git sources when preparing registry archives, so archive verification needs the same immutable package-tools source as the manifest. CI runs this command, including compilation of the extracted archive:

```sh
cargo package --locked --allow-dirty --config 'patch.crates-io.spatie-laravel-package-tools.git="https://github.com/spatie/laravel-package-tools-rust"' --config 'patch.crates-io.spatie-laravel-package-tools.rev="f5a00d0986f79b9270a9269739f67baa942b23e1"'
```

It creates a local archive only. It does not publish either package. Keep the verification revision aligned with `Cargo.toml` when updating the dependency.

Check the minimum supported Rust version:

```sh
rustup toolchain install 1.99.0 --profile minimal
cargo +1.99.0 test --locked --all-targets --all-features
cargo +1.99.0 test --locked --doc --all-features
```

Check security advisories:

```sh
cargo install cargo-audit --locked
cargo audit
```

CI runs stable checks on Linux, macOS and Windows, and the MSRV and audit checks on Linux. An audit requires access to the RustSec advisory database.

## Database isolation

The ordinary suite runs file-backed SQLite checks, including incompatible existing-table sentinels and configured-table Oh Dear loopback requests. The MySQL CI job runs the native scheduler against original source DDL on MySQL 8.4. It checks that migrations, synchronization, successful and failing commands, health reads and pruning preserve the original tables and sentinel rows.

To run that test locally, set `SCHEDULE_MONITOR_TEST_DATABASE_URL` to a new empty disposable database, then run:

```sh
cargo test --locked --all-features --test scheduler isolated_mysql_storage_preserves_original_source_ddl_and_rows -- --ignored --exact
```

Use `mysql://` for MySQL or `mariadb://` for MariaDB so the framework selects the correct grammar. The test leaves its fixture tables behind and refuses an existing source table. It does not drop tables or run application backups, crawls or external monitor calls. This backend test is explicitly ignored in the ordinary suite because it requires a disposable database; CI invokes it separately.
