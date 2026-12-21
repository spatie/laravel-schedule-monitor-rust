//! The real framework scheduler, console, clock, events and file-backed database.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use laravel::Application;
use laravel::config::database::ConnectionConfig;
use laravel::console::clap;
use laravel::container::Inject;
use laravel::testing::MakesConsoleRequests;
use laravel::time::Timestamp;
use spatie_schedule_monitor::{
    Health, MonitoredTask, OhDear, OhDearError, RegistrationError, ScheduleMonitor,
};

#[derive(Clone, Debug, Default)]
struct Fails(Arc<AtomicBool>);

#[derive(clap::Parser)]
#[command(name = "monitor:probe")]
struct Probe;

#[laravel::console::command]
impl Probe {
    async fn handle(self, fails: Inject<Fails>) -> u8 {
        tokio::time::sleep(Duration::from_millis(15)).await;
        if fails.0.load(Ordering::SeqCst) { 7 } else { 0 }
    }
}

fn at(app: &Application, timestamp: &str) {
    app.travel_to(timestamp.parse::<Timestamp>().unwrap());
}

fn application(path: &std::path::Path, monitor: ScheduleMonitor, fails: Fails) -> Application {
    with_schedule(path, monitor, fails, |schedule, registration| {
        for definition in registration.definitions() {
            definition
                .register(schedule.command("monitor:probe"))
                .without_overlapping();
        }
        schedule
            .call(|| async {})
            .name("unmonitored")
            .every_minute();
    })
}

fn with_schedule(
    path: &std::path::Path,
    monitor: ScheduleMonitor,
    fails: Fails,
    define: impl FnOnce(&mut laravel::schedule::Schedule, &ScheduleMonitor) + 'static,
) -> Application {
    let mut connection = ConnectionConfig::new(format!("sqlite://{}?mode=rwc", path.display()));
    connection.max_connections = 1;
    with_connection(
        connection,
        monitor,
        fails,
        spatie_schedule_monitor::Config {
            retry_delay: Duration::ZERO,
            ..Default::default()
        },
        define,
    )
}

fn with_connection(
    connection: ConnectionConfig,
    monitor: ScheduleMonitor,
    fails: Fails,
    policy: spatie_schedule_monitor::Config,
    define: impl FnOnce(&mut laravel::schedule::Schedule, &ScheduleMonitor) + 'static,
) -> Application {
    let registration = monitor.clone();
    monitor
        .install(
            Application::configure()
                .for_testing(env!("CARGO_MANIFEST_DIR"))
                .with_config(move |config, _| {
                    config.database.default = "monitor".into();
                    config.database.add_connection("monitor", connection);
                    config.queue.default = "database".into();
                    config.set(policy);
                })
                .with_services(move |services| {
                    services.instance(fails);
                })
                .with_errors(|errors, _| {
                    errors.report_all(|error| eprintln!("scheduler application error: {error:?}"));
                })
                .with_commands(|commands, _| {
                    commands.add::<Probe>();
                })
                .with_schedule(move |schedule, _| {
                    define(schedule, &registration);
                }),
        )
        .create()
}

async fn initialize(app: &Application, timestamp: &str) {
    at(app, timestamp);
    app.scope(async || laravel::resolve::<ScheduleMonitor>().await?.migrate().await)
        .await
        .unwrap();
    app.command("schedule-monitor:sync")
        .await
        .assert_successful();
}

fn monitor(name: &str, cron: &str, grace: u32) -> ScheduleMonitor {
    ScheduleMonitor::new([MonitoredTask::new(name, cron).unwrap().grace_minutes(grace)]).unwrap()
}

#[test]
fn table_names_reject_qualified_invalid_overlong_and_colliding_identifiers() {
    for (tasks, logs) in [
        ("", "logs"),
        ("1tasks", "logs"),
        ("schema.tasks", "logs"),
        ("tasks", "logs; DROP TABLE tasks"),
        ("tâches", "logs"),
        ("same", "SAME"),
        ("tasks", "a".repeat(47).as_str()),
    ] {
        assert!(matches!(
            monitor("probe", "* * * * *", 5).table_names(tasks, logs),
            Err(RegistrationError::InvalidTableName(_))
        ));
    }
}

async fn source_snapshot() -> serde_json::Value {
    let connection = laravel::db::default_connection().unwrap();
    let mut snapshot = Vec::new();
    for table in [
        "monitored_scheduled_tasks",
        "monitored_scheduled_task_log_items",
    ] {
        let columns = connection.schema().columns(table).await.unwrap();
        let indexes = connection.schema().indexes(table).await.unwrap();
        let foreign_keys = connection.schema().foreign_keys(table).await.unwrap();
        // Keep fixture SQL literal so the test supports both SQLx and native framework drivers.
        let sql = match table {
            "monitored_scheduled_tasks" => {
                "SELECT CAST(id AS CHAR), CAST(name AS CHAR), CAST(type AS CHAR), CAST(cron_expression AS CHAR), CAST(ping_url AS CHAR), CAST(last_started_at AS CHAR), CAST(last_finished_at AS CHAR), CAST(last_failed_at AS CHAR), CAST(last_skipped_at AS CHAR), CAST(registered_on_oh_dear_at AS CHAR), CAST(last_pinged_at AS CHAR), CAST(grace_time_in_minutes AS CHAR), CAST(created_at AS CHAR), CAST(updated_at AS CHAR), CAST(timezone AS CHAR) FROM monitored_scheduled_tasks ORDER BY id"
            }
            _ => {
                "SELECT CAST(id AS CHAR), CAST(monitored_scheduled_task_id AS CHAR), CAST(type AS CHAR), CAST(meta AS CHAR), CAST(created_at AS CHAR), CAST(updated_at AS CHAR) FROM monitored_scheduled_task_log_items ORDER BY id"
            }
        };
        let rows = connection.query(sql).select().await.unwrap();
        let rows: Vec<Vec<Option<String>>> = rows
            .iter()
            .map(|row| {
                (0..columns.len())
                    .map(|index| row.try_get(index).unwrap())
                    .collect()
            })
            .collect();
        snapshot.push(serde_json::json!({"columns": format!("{columns:?}"), "indexes": format!("{indexes:?}"), "foreign_keys": format!("{foreign_keys:?}"), "rows": rows}));
    }
    serde_json::json!(snapshot)
}

async fn isolated_storage_preserves_source_tables(
    connection: ConnectionConfig,
    source: &'static str,
) {
    let definition = MonitoredTask::new("probe", "0 2 * * 1")
        .unwrap()
        .timezone("Europe/Brussels")
        .unwrap()
        .grace_minutes(45);
    let monitor = ScheduleMonitor::new([definition.clone()])
        .unwrap()
        .table_names(
            "rust_monitored_scheduled_tasks",
            "rust_monitored_scheduled_task_log_items",
        )
        .unwrap();
    let fails = Fails::default();
    let app = with_connection(
        connection,
        monitor.clone(),
        fails.clone(),
        Default::default(),
        move |schedule, _| {
            definition
                .register(schedule.command("monitor:probe"))
                .without_overlapping();
        },
    );
    at(&app, "2026-11-30T00:59:00Z");
    let before = app.scope(async || {
        let connection = laravel::db::default_connection().unwrap();
        // Only a fresh disposable fixture database is accepted. Never drop existing tables.
        assert!(!connection.schema().has_table("monitored_scheduled_tasks").await.unwrap());
        for statement in source.split(';').filter(|sql| !sql.trim().is_empty()) {
            connection.query(statement).statement().await.unwrap();
        }
        connection.query("INSERT INTO monitored_scheduled_tasks (id, name, type, cron_expression, timezone, grace_time_in_minutes, last_finished_at) VALUES (42, 'probe', 'command', '0 3 * * *', 'Europe/Brussels', 17, '2026-10-30 03:00:00')").statement().await.unwrap();
        connection.query("INSERT INTO monitored_scheduled_task_log_items (id, monitored_scheduled_task_id, type, meta, created_at) VALUES (43, 42, 'finished', '{\"sentinel\":\"untouched\"}', '2026-10-30 03:00:00')").statement().await.unwrap();
        let before = source_snapshot().await;
        // An unconfigured migration reports the conflict instead of adopting the source schema.
        let error = ScheduleMonitor::new([]).unwrap().migrate().await.unwrap_err();
        assert!(matches!(error.downcast_ref::<RegistrationError>(), Some(RegistrationError::IncompatibleSchema(table)) if table == "monitored_scheduled_tasks"));
        monitor.migrate().await.unwrap();
        monitor.migrate().await.unwrap();
        before
    }).await;
    app.command("schedule-monitor:sync")
        .await
        .assert_successful();
    app.command("schedule:run").await.assert_successful();
    app.scope(async || assert!(monitor.logs("probe").await.unwrap().is_empty()))
        .await;
    at(&app, "2026-11-30T01:00:00Z");
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        let boundary = monitor
            .statuses("2026-12-07T01:45:00Z".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(boundary[0].health, Health::Healthy);
        assert_eq!(
            boundary[0].deadline_at,
            "2026-12-07T01:45:00Z"
                .parse::<Timestamp>()
                .unwrap()
                .as_millisecond()
        );
        assert_eq!(
            monitor
                .statuses("2026-12-07T01:45:00.001Z".parse().unwrap())
                .await
                .unwrap()[0]
                .health,
            Health::Late
        );
    })
    .await;
    fails.0.store(true, Ordering::SeqCst);
    at(&app, "2026-12-07T01:00:00Z");
    app.command("schedule:run").await.assert_exit_code(1);
    app.command("schedule-monitor:verify")
        .await
        .assert_exit_code(1);
    app.scope(async || {
        let logs = monitor.logs("probe").await.unwrap();
        assert_eq!(
            logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
            ["starting", "finished", "starting", "failed"]
        );
        assert_eq!(logs[1].exit_code, Some(0));
        assert_eq!(logs[3].exit_code, Some(7));
        assert!(logs[3].runtime_ms.unwrap() >= 15);
        let state = &monitor.tasks().await.unwrap()[0];
        assert_eq!(state.grace_minutes, 45);
        assert_eq!(state.last_result.as_deref(), Some("failed"));
        monitor
            .set_ping_url("probe", Some("http://127.0.0.1:1/ping"))
            .await
            .unwrap();
    })
    .await;
    fails.0.store(false, Ordering::SeqCst);
    at(&app, "2026-12-14T01:00:00Z");
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        assert!(
            monitor
                .logs("probe")
                .await
                .unwrap()
                .last()
                .unwrap()
                .ping_pending
        );
        monitor.set_ping_url("probe", None).await.unwrap();
        assert!(
            !monitor
                .logs("probe")
                .await
                .unwrap()
                .last()
                .unwrap()
                .ping_pending
        );
    })
    .await;
    at(&app, "2027-02-01T00:00:00Z");
    app.command("schedule-monitor:prune --days 30")
        .await
        .assert_successful();
    app.scope(async || {
        assert!(monitor.logs("probe").await.unwrap().is_empty());
        assert_eq!(
            monitor.tasks().await.unwrap()[0].last_result.as_deref(),
            Some("finished")
        );
        let empty = ScheduleMonitor::new([])
            .unwrap()
            .table_names(
                "rust_monitored_scheduled_tasks",
                "rust_monitored_scheduled_task_log_items",
            )
            .unwrap();
        empty.sync(true).await.unwrap();
        assert_eq!(empty.tasks().await.unwrap().len(), 1);
        empty.sync(false).await.unwrap();
        assert!(empty.tasks().await.unwrap().is_empty());
        // Longest accepted names leave native indexes within PostgreSQL/MySQL limits too.
        let longest = ScheduleMonitor::new([])
            .unwrap()
            .table_names(&"t".repeat(46), &"l".repeat(46))
            .unwrap();
        longest.migrate().await.unwrap();
        longest.migrate().await.unwrap();
        assert!(longest.tasks().await.unwrap().is_empty());
        assert!(longest.logs("probe").await.unwrap().is_empty());
        assert_eq!(source_snapshot().await, before);
    })
    .await;
}

#[tokio::test]
async fn isolated_sqlite_storage_never_changes_incompatible_source_schema_or_rows() {
    let directory = tempfile::tempdir().unwrap();
    let mut connection = ConnectionConfig::new(format!(
        "sqlite://{}?mode=rwc",
        directory.path().join("monitor.sqlite").display()
    ));
    connection.max_connections = 1;
    // SQLite representation of the incompatible source tables, not a replacement framework API.
    isolated_storage_preserves_source_tables(connection, "
        CREATE TABLE monitored_scheduled_tasks (id INTEGER PRIMARY KEY, name TEXT NOT NULL, type TEXT, cron_expression TEXT NOT NULL, ping_url TEXT, last_started_at DATETIME, last_finished_at DATETIME, last_failed_at DATETIME, last_skipped_at DATETIME, registered_on_oh_dear_at DATETIME, last_pinged_at DATETIME, grace_time_in_minutes INTEGER NOT NULL, created_at TIMESTAMP, updated_at TIMESTAMP, timezone TEXT NOT NULL);
        CREATE TABLE monitored_scheduled_task_log_items (id INTEGER PRIMARY KEY, monitored_scheduled_task_id INTEGER NOT NULL REFERENCES monitored_scheduled_tasks(id) ON DELETE CASCADE, type TEXT NOT NULL, meta JSON, created_at TIMESTAMP, updated_at TIMESTAMP);
    ").await;
}

#[cfg(feature = "database-mysql")]
#[tokio::test]
#[ignore = "requires SCHEDULE_MONITOR_TEST_DATABASE_URL pointing to an empty disposable MySQL/MariaDB database"]
async fn isolated_mysql_storage_preserves_original_source_ddl_and_rows() {
    let connection = ConnectionConfig::new(
        std::env::var("SCHEDULE_MONITOR_TEST_DATABASE_URL")
            .expect("supply a disposable database URL"),
    );
    isolated_storage_preserves_source_tables(
        connection,
        include_str!("fixtures/php-monitor-schema.sql"),
    )
    .await;
}

#[tokio::test]
async fn concurrent_tasks_persist_every_event_with_multiple_sqlite_connections() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("monitor.sqlite");
    let mut connection = ConnectionConfig::new(format!("sqlite://{}?mode=rwc", path.display()));
    connection.max_connections = 4;
    let monitor = ScheduleMonitor::new(
        (0..12)
            .map(|index| MonitoredTask::new(format!("concurrent-{index}"), "* * * * *").unwrap()),
    )
    .unwrap();
    let app = with_connection(
        connection,
        monitor.clone(),
        Fails::default(),
        spatie_schedule_monitor::Config::default(),
        |schedule, registration| {
            for definition in registration.definitions() {
                definition.register(schedule.call(|| async {}));
            }
        },
    );
    initialize(&app, "2026-11-30T12:00:00Z").await;
    for _ in 0..3 {
        app.command("schedule:run").await.assert_successful();
    }
    app.scope(async || {
        for definition in monitor.definitions() {
            let logs = monitor.logs(definition.name()).await.unwrap();
            assert_eq!(
                logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
                [
                    "starting", "finished", "starting", "finished", "starting", "finished"
                ]
            );
        }
    })
    .await;
}

#[tokio::test]
async fn a_transient_sqlite_write_lock_preserves_events_without_rerunning_the_task() {
    let directory = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}?mode=rwc",
        directory.path().join("monitor.sqlite").display()
    );
    let mut connection = ConnectionConfig::new(url.clone()).initialize("PRAGMA busy_timeout = 100");
    connection.max_connections = 4;
    let calls = Arc::new(AtomicUsize::new(0));
    let monitor = monitor("contended", "* * * * *", 5);
    let app = with_connection(
        connection,
        monitor.clone(),
        Fails::default(),
        spatie_schedule_monitor::Config::default(),
        {
            let calls = Arc::clone(&calls);
            move |schedule, registration| {
                registration
                    .definitions()
                    .next()
                    .unwrap()
                    .register(schedule.call(move || {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.fetch_add(1, Ordering::SeqCst);
                        }
                    }));
            }
        },
    );
    initialize(&app, "2026-11-30T12:00:00Z").await;

    let pool = app
        .scope(async || laravel::db::default_connection().unwrap())
        .await;
    let mut writer = pool.begin().await.unwrap();
    writer
        .query("UPDATE monitored_scheduled_tasks SET running = 0")
        .statement()
        .await
        .unwrap();
    let rolled_back = Arc::new(tokio::sync::Notify::new());
    app.scope({
        let rolled_back = Arc::clone(&rolled_back);
        async move || {
            laravel::db::listen(move |query| {
                if query.sql == "ROLLBACK" {
                    rolled_back.notify_one();
                }
            });
        }
    })
    .await;

    // Release the writer only after a real busy-timeout failure, not after a guessed delay.
    let (result, ()) = tokio::join!(app.command("schedule:run"), async {
        tokio::time::timeout(Duration::from_secs(10), rolled_back.notified())
            .await
            .expect("the blocked monitor transaction must roll back");
        writer.rollback().await.unwrap();
    });
    result.assert_successful();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    app.scope(async || {
        let logs = monitor.logs("contended").await.unwrap();
        assert_eq!(
            logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
            ["starting", "finished"]
        );
        assert!(!monitor.tasks().await.unwrap()[0].running);
    })
    .await;
    pool.close().await;
}

#[tokio::test]
async fn real_commands_persist_success_failure_runtime_and_recovery_across_applications() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("monitor.sqlite");
    let monitor = monitor("probe", "*/10 * * * *", 5);
    let fails = Fails::default();
    let app = application(&path, monitor.clone(), fails.clone());
    initialize(&app, "2026-11-30T12:00:00Z").await;
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        let logs = monitor.logs("probe").await.unwrap();
        assert_eq!(
            logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
            ["starting", "finished"]
        );
        assert_eq!(logs[1].exit_code, Some(0));
        assert!(logs[1].runtime_ms.unwrap() >= 15);
        assert!(monitor.logs("unmonitored").await.unwrap().is_empty());
    })
    .await;

    fails.0.store(true, Ordering::SeqCst);
    at(&app, "2026-11-30T12:10:00Z");
    app.command("schedule:run").await.assert_exit_code(1);
    app.command("schedule-monitor:verify")
        .await
        .assert_exit_code(1);
    let listing = app.command("schedule-monitor:list").await;
    listing.assert_successful();
    let listing: serde_json::Value = serde_json::from_str(listing.output()).unwrap();
    assert_eq!(listing[0]["health"], "failed");
    app.scope(async || {
        let logs = monitor.logs("probe").await.unwrap();
        assert_eq!(
            logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
            ["starting", "finished", "starting", "failed"]
        );
        assert_eq!(logs[3].exit_code, Some(7));
        assert!(logs[3].failure_message.is_some());
        assert!(logs[3].runtime_ms.unwrap() >= 15);
    })
    .await;

    let reopened = application(&path, monitor.clone(), Fails::default());
    at(&reopened, "2026-11-30T12:10:00Z");
    reopened
        .scope(async || {
            assert_eq!(
                monitor.tasks().await.unwrap()[0].last_result.as_deref(),
                Some("failed")
            );
            assert_eq!(monitor.logs("probe").await.unwrap().len(), 4);
        })
        .await;
    // Same frozen timestamp: terminal event ordering, not timestamp comparison, determines recovery.
    reopened.command("schedule:run").await.assert_successful();
    reopened
        .command("schedule-monitor:verify")
        .await
        .assert_successful();
}

#[tokio::test]
async fn weekly_crawl_has_a_strict_45_minute_deadline() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("search-crawl", "0 2 * * 1", 45);
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    initialize(&app, "2026-11-30T01:59:00Z").await;
    app.scope(async || {
        let status = monitor
            .statuses("2026-11-30T02:45:00Z".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(status[0].health, Health::Healthy);
        assert_eq!(
            status[0].next_due_at,
            "2026-11-30T02:00:00Z"
                .parse::<Timestamp>()
                .unwrap()
                .as_millisecond()
        );
        assert_eq!(
            monitor
                .statuses("2026-11-30T02:45:00.001Z".parse().unwrap())
                .await
                .unwrap()[0]
                .health,
            Health::Late
        );
    })
    .await;
    at(&app, "2026-11-30T02:00:47Z");
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        assert_eq!(
            monitor
                .statuses("2026-12-07T02:45:00Z".parse().unwrap())
                .await
                .unwrap()[0]
                .health,
            Health::Healthy
        );
        assert_eq!(
            monitor
                .statuses("2026-12-07T02:45:00.001Z".parse().unwrap())
                .await
                .unwrap()[0]
                .health,
            Health::Late
        );
    })
    .await;
}

#[tokio::test]
async fn ten_minute_tasks_stay_late_after_a_missed_deadline_instead_of_resetting_each_period() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("publish", "*/10 * * * *", 5);
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    initialize(&app, "2026-11-30T12:00:33Z").await;
    app.scope(async || {
        for (time, expected) in [
            ("12:05:00", Health::Healthy),
            ("12:05:01", Health::Late),
            ("12:10:00", Health::Late),
        ] {
            let now = format!("2026-11-30T{time}Z").parse().unwrap();
            assert_eq!(
                monitor.statuses(now).await.unwrap()[0].health,
                expected,
                "{time}"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn scheduler_uses_utc_even_across_brussels_dst_and_ignores_not_due_minutes() {
    assert!(matches!(
        MonitoredTask::new("crawl", "0 2 * * 1")
            .unwrap()
            .timezone("Invalid/Timezone"),
        Err(RegistrationError::UnsupportedTimezone(_))
    ));
    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("crawl", "0 2 * * 1", 45);
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    // Monday before DST ends: 02:00 Brussels is 00:00 UTC, not due for a 02:00 UTC task.
    initialize(&app, "2026-10-19T02:00:00+02:00").await;
    app.command("schedule:run").await.assert_successful();
    app.scope(async || assert!(monitor.logs("crawl").await.unwrap().is_empty()))
        .await;
    at(&app, "2026-10-19T04:00:00+02:00");
    app.command("schedule:run").await.assert_successful();
    // After DST, 03:00 Brussels is 02:00 UTC.
    at(&app, "2026-10-26T03:00:00+01:00");
    app.command("schedule:run").await.assert_successful();
    app.scope(async || assert_eq!(monitor.logs("crawl").await.unwrap().len(), 4))
        .await;
}

#[tokio::test]
async fn syncing_preserves_history_supports_keep_old_and_prunes_strictly_older_logs() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("monitor.sqlite");
    let monitor = monitor("probe", "0 * * * *", 5);
    let app = application(&path, monitor.clone(), Fails::default());
    initialize(&app, "2026-10-31T12:00:00Z").await;
    app.command("schedule:run").await.assert_successful();
    at(&app, "2026-11-30T12:00:00Z");
    app.command("schedule-monitor:sync")
        .await
        .assert_successful();
    app.scope(async || {
        assert_eq!(monitor.prune(30).await.unwrap(), 0);
        assert!(monitor.tasks().await.unwrap()[0].last_finished_at.is_some());
    })
    .await;
    at(&app, "2026-11-30T12:00:00.001Z");
    app.command("schedule-monitor:prune --days 30")
        .await
        .assert_successful()
        .assert_output_contains("2");
    app.scope(async || {
        assert!(monitor.logs("probe").await.unwrap().is_empty());
        assert!(monitor.tasks().await.unwrap()[0].last_finished_at.is_some());
    })
    .await;
    let empty = ScheduleMonitor::new([]).unwrap();
    app.scope(async || {
        empty.sync(true).await.unwrap();
        assert_eq!(empty.tasks().await.unwrap().len(), 1);
        empty.sync(false).await.unwrap();
        assert!(empty.tasks().await.unwrap().is_empty());
    })
    .await;
}

#[tokio::test]
async fn absent_sync_fails_verification_instead_of_reporting_an_empty_healthy_schedule() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("probe", "* * * * *", 5);
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    app.scope(async || laravel::resolve::<ScheduleMonitor>().await?.migrate().await)
        .await
        .unwrap();
    app.scope(async || {
        let error = monitor.statuses(laravel::now().timestamp()).await.unwrap_err();
        assert!(matches!(error.downcast_ref::<RegistrationError>(), Some(RegistrationError::NotSynchronized(name)) if name == "probe"));
    }).await;
    app.command("schedule-monitor:verify")
        .await
        .assert_exit_code(1);
}

#[tokio::test]
async fn a_task_awaiting_sync_leaves_the_health_of_synchronized_tasks_readable() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("monitor.sqlite");
    let fails = Fails::default();
    let app = application(&path, monitor("probe", "*/10 * * * *", 5), fails.clone());
    initialize(&app, "2026-11-30T12:00:00Z").await;
    fails.0.store(true, Ordering::SeqCst);
    app.command("schedule:run").await.assert_exit_code(1);

    // A deploy adds a task to the schedule, and schedule-monitor:sync hasn't run since.
    let deployed = ScheduleMonitor::new([
        MonitoredTask::new("probe", "*/10 * * * *")
            .unwrap()
            .grace_minutes(5),
        MonitoredTask::new("invoices", "0 7 * * *").unwrap(),
    ])
    .unwrap();
    app.scope(async || {
        let now = laravel::now().timestamp();
        let error = deployed.statuses(now).await.unwrap_err();
        assert!(matches!(error.downcast_ref::<RegistrationError>(), Some(RegistrationError::NotSynchronized(name)) if name == "invoices"));
        let probe = deployed.status("probe", now).await.unwrap().unwrap();
        assert_eq!(probe.health, Health::Failed);
        assert!(deployed.status("invoices", now).await.unwrap().is_none());
        let error = deployed.status("missing", now).await.unwrap_err();
        assert!(matches!(error.downcast_ref::<RegistrationError>(), Some(RegistrationError::UnknownTask(name)) if name == "missing"));
    })
    .await;

    fails.0.store(false, Ordering::SeqCst);
    app.command("schedule:run").await.assert_successful();
    let reopened = application(&path, deployed.clone(), Fails::default());
    at(&reopened, "2026-11-30T12:00:00Z");
    reopened
        .scope(async || {
            let now = laravel::now().timestamp();
            let probe = deployed.status("probe", now).await.unwrap().unwrap();
            assert_eq!(probe.name, "probe");
            assert_eq!(probe.health, Health::Healthy);
            assert_eq!(probe.next_due_at, 1_796_040_600_000);
            assert_eq!(probe.deadline_at, 1_796_040_900_000);
            assert_eq!(
                deployed
                    .status("probe", "2026-11-30T12:15:00Z".parse().unwrap())
                    .await
                    .unwrap()
                    .unwrap()
                    .health,
                Health::Healthy
            );
            assert_eq!(
                deployed
                    .status("probe", "2026-11-30T12:15:00.001Z".parse().unwrap())
                    .await
                    .unwrap()
                    .unwrap()
                    .health,
                Health::Late
            );
        })
        .await;
    reopened
        .command("schedule-monitor:verify")
        .await
        .assert_exit_code(1);
    reopened
        .command("schedule-monitor:sync")
        .await
        .assert_successful();
    reopened
        .command("schedule-monitor:verify")
        .await
        .assert_successful();
    reopened
        .scope(async || {
            let invoices = deployed
                .status("invoices", laravel::now().timestamp())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(invoices.name, "invoices");
            assert_eq!(invoices.health, Health::Healthy);
        })
        .await;
}

#[test]
fn it_rejects_empty_task_names_and_invalid_cron_expressions() {
    assert!(matches!(
        MonitoredTask::new("", "* * * * *"),
        Err(RegistrationError::InvalidName(_))
    ));
    for expression in ["61 * * * *", "* * * * * *"] {
        assert!(matches!(
            MonitoredTask::new("probe", expression),
            Err(RegistrationError::InvalidCron(_))
        ));
    }
}

#[test]
fn it_rejects_duplicate_task_names() {
    assert!(matches!(ScheduleMonitor::new([
            MonitoredTask::new("same", "* * * * *").unwrap(),
            MonitoredTask::new("same", "0 * * * *").unwrap()
        ]), Err(RegistrationError::InvalidName(name)) if name == "same"));
}

#[test]
fn it_rejects_invalid_monitor_urls_without_exposing_the_input() {
    for url in [
        "not a URL",
        "file:///secret-path",
        "https://user:secret@example.test",
        "https://example.test/ping?secret=value",
        "https://example.test/ping#secret",
    ] {
        let error = OhDear::new(url, "token").unwrap_err();
        assert!(matches!(error, OhDearError::InvalidUrl));
        assert!(!format!("{error} {error:?}").contains("secret"));
        let client = OhDear::new("https://example.test/api", "token").unwrap();
        assert!(matches!(
            client.ping_endpoint(url),
            Err(OhDearError::InvalidUrl)
        ));
    }
}

#[tokio::test]
async fn it_reports_missing_api_configuration_without_sending_http_requests() {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .create();
    app.scope(async || {
        let http = laravel::http::client::fake().prevent_stray_requests();
        let client = OhDear::new("https://example.test/api", "").unwrap();
        let missing_id = client.verify(0).await.unwrap_err();
        assert!(matches!(
            missing_id.downcast_ref::<OhDearError>(),
            Some(OhDearError::MissingMonitorId)
        ));
        let missing_token = client.verify(123).await.unwrap_err();
        assert!(matches!(
            missing_token.downcast_ref::<OhDearError>(),
            Some(OhDearError::MissingToken)
        ));
        http.assert_nothing_sent();
    })
    .await;
}

#[test]
fn it_redacts_monitor_credentials_and_urls_from_debug_output() {
    let client = OhDear::new("https://example.test/api", "secret-test-token").unwrap();
    assert!(!format!("{client:?}").contains("secret-test-token"));
    assert!(!format!("{client:?}").contains("example.test"));
}

#[tokio::test]
async fn native_skips_and_constraint_and_hook_failures_are_persisted_without_false_successes() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = ScheduleMonitor::new([
        MonitoredTask::new("skip", "0 * * * *")
            .unwrap()
            .timezone("Europe/Brussels")
            .unwrap(),
        MonitoredTask::new("constraint", "0 * * * *")
            .unwrap()
            .timezone("Europe/Brussels")
            .unwrap(),
        MonitoredTask::new("hook", "0 * * * *")
            .unwrap()
            .timezone("Europe/Brussels")
            .unwrap(),
    ])
    .unwrap();
    let app = with_schedule(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
        |schedule, registry| {
            registry
                .register("skip", schedule.command("monitor:probe"))
                .unwrap()
                .when(|| async { false });
            registry
                .register("constraint", schedule.command("monitor:probe"))
                .unwrap()
                .when(|| async {
                    Err::<bool, _>(laravel::Error::from(std::io::Error::other(
                        "constraint failed",
                    )))
                });
            registry
                .register("hook", schedule.command("monitor:probe"))
                .unwrap()
                .after(
                    |_: laravel::event::Event<laravel::schedule::TaskResult>| async {
                        Err::<(), _>(laravel::Error::from(std::io::Error::other("hook failed")))
                    },
                );
        },
    );
    initialize(&app, "2026-11-30T12:00:00Z").await;
    app.command("schedule:run").await.assert_exit_code(1);
    app.scope(async || {
        assert_eq!(
            monitor
                .logs("skip")
                .await
                .unwrap()
                .iter()
                .map(|log| log.kind.clone())
                .collect::<Vec<_>>(),
            ["skipped"]
        );
        let constraints = monitor.logs("constraint").await.unwrap();
        assert_eq!(constraints.len(), 1);
        assert_eq!(constraints[0].kind, "failed");
        assert!(
            constraints[0]
                .failure_message
                .as_deref()
                .unwrap()
                .contains("constraint failed")
        );
        let hooks = monitor.logs("hook").await.unwrap();
        assert_eq!(
            hooks
                .iter()
                .map(|log| log.kind.as_str())
                .collect::<Vec<_>>(),
            ["starting", "failed"]
        );
        assert_eq!(hooks[1].exit_code, Some(0));
        assert!(
            hooks[1]
                .failure_message
                .as_deref()
                .unwrap()
                .contains("hook failed")
        );
        let statuses = monitor
            .statuses("2026-11-30T12:05:00.001Z".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(
            statuses
                .iter()
                .map(|status| status.health)
                .collect::<Vec<_>>(),
            [Health::Failed, Health::Failed, Health::Late]
        );
    })
    .await;
}

#[tokio::test]
async fn cron_day_fields_use_the_same_union_semantics_as_native_tasks() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("union", "0 2 15 * 1", 5);
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    initialize(&app, "2026-11-08T12:00:00Z").await;
    app.scope(async || {
        let statuses = monitor
            .statuses("2026-11-09T02:05:00Z".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(
            statuses[0].next_due_at,
            "2026-11-09T02:00:00Z"
                .parse::<Timestamp>()
                .unwrap()
                .as_millisecond()
        );
    })
    .await;
    at(&app, "2026-11-09T02:00:00Z");
    app.command("schedule:run").await.assert_successful();
    // The 15th is Sunday; either day field is sufficient.
    at(&app, "2026-11-15T02:00:00Z");
    app.command("schedule:run").await.assert_successful();
    app.scope(async || assert_eq!(monitor.logs("union").await.unwrap().len(), 4))
        .await;
}

async fn http_server(
    responses: impl FnOnce(&str) -> Vec<(u16, serde_json::Value)>,
) -> (
    String,
    tokio::task::JoinHandle<Vec<(String, serde_json::Value)>>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let responses = responses(&base);
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for (status, body) in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let (headers, body_start, length) = loop {
                let mut chunk = [0; 4096];
                let read = stream.read(&mut chunk).await.unwrap();
                assert_ne!(read, 0);
                data.extend_from_slice(&chunk[..read]);
                if let Some(header_end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                    let headers = String::from_utf8(data[..header_end].to_vec()).unwrap();
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_lowercase()
                                .strip_prefix("content-length: ")
                                .map(|length| length.parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    break (headers, header_end + 4, length);
                }
            };
            while data.len() < body_start + length {
                let mut chunk = [0; 4096];
                let read = stream.read(&mut chunk).await.unwrap();
                assert_ne!(read, 0);
                data.extend_from_slice(&chunk[..read]);
            }
            requests.push((
                headers,
                if length == 0 {
                    serde_json::Value::Null
                } else {
                    serde_json::from_slice(&data[body_start..body_start + length]).unwrap()
                },
            ));
            let body = serde_json::to_string(&body).unwrap();
            stream.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
        requests
    });
    (base, task)
}

#[tokio::test]
async fn oh_dear_provisioning_and_pings_use_real_http_and_retain_failed_delivery_for_retry() {
    use serde_json::json;
    let (base, server) = http_server(|base| {
        vec![
            (
                200,
                json!([{"name": "probe", "ping_url": format!("{base}/ping/probe")} ]),
            ),
            (503, json!({})),
            (503, json!({})),
            (503, json!({})),
            (200, json!({})),
            (200, json!({})),
        ]
    })
    .await;
    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("probe", "*/10 * * * *", 45)
        .table_names("custom_tasks", "custom_logs")
        .unwrap();
    let fails = Fails::default();
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        fails.clone(),
    );
    initialize(&app, "2026-11-30T12:00:00Z").await;
    let client = OhDear::new(&format!("{base}/api"), "test-token").unwrap();
    app.scope(async || client.sync(42, &monitor).await)
        .await
        .unwrap();
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        let events = laravel::event::fake();
        assert!(client.flush_pings(&monitor, 10).await.is_err());
        events.assert_dispatched_where::<spatie_schedule_monitor::OhDearPingFailed>(|event| {
            event.attempts == 3 && event.status == Some(503) && event.log.kind == "finished"
        });
        assert!(monitor.logs("probe").await.unwrap()[1].ping_pending);
        assert!(monitor.tasks().await.unwrap()[0].last_pinged_at.is_none());
        assert_eq!(client.flush_pings(&monitor, 10).await.unwrap().sent, 1);
        assert!(!monitor.logs("probe").await.unwrap()[1].ping_pending);
        assert!(monitor.tasks().await.unwrap()[0].last_pinged_at.is_some());
    })
    .await;
    fails.0.store(true, Ordering::SeqCst);
    at(&app, "2026-11-30T12:10:00Z");
    app.command("schedule:run").await.assert_exit_code(1);
    app.scope(async || assert_eq!(client.flush_pings(&monitor, 10).await.unwrap().sent, 1))
        .await;
    let requests = tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
    assert!(
        requests[0]
            .0
            .starts_with("POST /api/monitors/42/cron-checks/sync ")
    );
    assert!(
        requests[0]
            .0
            .to_lowercase()
            .contains("authorization: bearer test-token")
    );
    assert_eq!(
        requests[0].1["cron_checks"][0],
        json!({"name":"probe", "type":"cron", "cron_expression":"*/10 * * * *", "grace_time_in_minutes":45, "server_timezone":"UTC", "description":""})
    );
    assert!(requests[1].0.starts_with("POST /ping/probe/finished "));
    assert_eq!(requests[1].1, requests[4].1);
    assert_eq!(requests[1].1["exit_code"], 0);
    assert!(requests[1].1["runtime"].as_f64().unwrap() >= 0.015);
    assert_eq!(requests.len(), 6);
    assert!(requests[5].0.starts_with("POST /ping/probe/failed "));
    assert!(
        requests[5].1["failure_message"]
            .as_str()
            .unwrap()
            .contains('7')
    );
}

#[tokio::test]
async fn native_http_fakes_observe_retry_errors_and_the_strict_ping_expiry_boundary() {
    use laravel::http::client;

    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("probe", "* * * * *", 5);
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    initialize(&app, "2026-11-30T12:00:00Z").await;
    app.scope(async || {
        monitor
            .set_ping_url("probe", Some("https://monitor.example/ping-secret"))
            .await
            .unwrap();
    })
    .await;
    app.command("schedule:run").await.assert_successful();
    at(&app, "2026-11-30T12:01:00Z");
    app.command("schedule:run").await.assert_successful();
    at(&app, "2026-11-30T12:10:00Z");
    app.scope(async || {
        let failed = || client::response().status(503).body("response-secret");
        let http = client::fake().prevent_stray_requests().with(
            "https://monitor.example/ping-secret/finished",
            client::sequence()
                .push(failed())
                .push(failed())
                .push(failed())
                .push(200),
        );
        let client = OhDear::new("https://api.example", "api-secret").unwrap();
        let first = monitor.logs("probe").await.unwrap()[1].id;
        let error = client.ping(&monitor, first).await.unwrap_err();
        let details = format!("{error} {error:?}");
        assert!(details.contains("503"));
        for secret in [
            "api-secret",
            "ping-secret",
            "response-secret",
            "monitor.example",
        ] {
            assert!(!details.contains(secret));
        }
        http.assert_sent_count(3);
        assert!(monitor.logs("probe").await.unwrap()[1].ping_pending);

        at(&app, "2026-11-30T12:10:00.001Z");
        let report = client.flush_pings(&monitor, 10).await.unwrap();
        assert_eq!((report.sent, report.expired), (1, 1));
        http.assert_sent_count(4);
        assert!(
            http.sent()
                .iter()
                .all(|request| request.header("authorization").is_none())
        );
        assert!(
            monitor
                .logs("probe")
                .await
                .unwrap()
                .iter()
                .all(|log| !log.ping_pending)
        );
    })
    .await;
}

#[tokio::test]
async fn pending_pings_survive_pruning_then_expire_without_network_requests() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("probe", "0 * * * *", 5)
        .table_names("outbox_tasks", "outbox_logs")
        .unwrap()
        .send_starting_ping(true);
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    initialize(&app, "2026-10-30T12:00:00Z").await;
    app.scope(async || {
        monitor
            .set_ping_url("probe", Some("http://127.0.0.1:1/ping"))
            .await
    })
    .await
    .unwrap();
    app.command("schedule:run").await.assert_successful();
    at(&app, "2026-11-30T12:00:00Z");
    app.scope(async || {
        assert_eq!(monitor.prune(30).await.unwrap(), 0);
        let client = OhDear::new("http://127.0.0.1:1/api", "unused").unwrap();
        let report = client.flush_pings(&monitor, 10).await.unwrap();
        assert_eq!((report.sent, report.expired), (0, 2));
        assert_eq!(monitor.prune(30).await.unwrap(), 2);
    })
    .await;
}

#[tokio::test]
async fn real_child_process_success_and_failure_are_observed_by_the_native_scheduler() {
    let directory = tempfile::tempdir().unwrap();
    let output_directory = directory.path().to_owned();
    let monitor = ScheduleMonitor::new([
        MonitoredTask::new("rust-version", "* * * * *")
            .unwrap()
            .store_output(true),
        MonitoredTask::new("rust-invalid", "* * * * *")
            .unwrap()
            .store_output(true),
    ])
    .unwrap();
    let app = with_schedule(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
        move |schedule, registry| {
            registry
                .register("rust-version", schedule.exec("rustc"))
                .unwrap()
                .args(["--version"])
                .send_output_to(output_directory.join("version.txt"));
            registry
                .register("rust-invalid", schedule.exec("rustc"))
                .unwrap()
                .args(["--invalid-monitor-test-option"])
                .send_output_to(output_directory.join("invalid.txt"));
        },
    );
    initialize(&app, "2026-11-30T12:00:00Z").await;
    app.command("schedule:run").await.assert_exit_code(1);
    app.scope(async || {
        let success = monitor.logs("rust-version").await.unwrap();
        assert_eq!(
            success
                .iter()
                .map(|log| log.kind.as_str())
                .collect::<Vec<_>>(),
            ["starting", "finished"]
        );
        assert_eq!(success[1].exit_code, Some(0));
        assert!(success[1].output.as_deref().unwrap().starts_with("rustc "));
        let failed = monitor.logs("rust-invalid").await.unwrap();
        assert_eq!(
            failed
                .iter()
                .map(|log| log.kind.as_str())
                .collect::<Vec<_>>(),
            ["starting", "failed"]
        );
        assert_ne!(failed[1].exit_code, Some(0));
        assert!(
            failed[1]
                .output
                .as_deref()
                .unwrap()
                .contains("invalid-monitor-test-option")
        );
    })
    .await;
}

#[tokio::test]
async fn remote_exclusion_cancels_pending_delivery_without_disabling_local_monitoring() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("monitor.sqlite");
    let original = monitor("probe", "* * * * *", 5);
    let app = application(&path, original.clone(), Fails::default());
    initialize(&app, "2026-11-30T12:00:00Z").await;
    app.scope(async || {
        original
            .set_ping_url("probe", Some("http://127.0.0.1:1/ping"))
            .await
    })
    .await
    .unwrap();
    app.command("schedule:run").await.assert_successful();
    app.scope(async || assert!(original.logs("probe").await.unwrap()[1].ping_pending))
        .await;
    drop(app);

    let excluded = ScheduleMonitor::new([MonitoredTask::new("probe", "* * * * *")
        .unwrap()
        .monitor_at_oh_dear(false)])
    .unwrap();
    assert!(excluded.cron_checks().is_empty());
    let app = application(&path, excluded.clone(), Fails::default());
    initialize(&app, "2026-11-30T12:01:00Z").await;
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        let logs = excluded.logs("probe").await.unwrap();
        assert_eq!(logs.len(), 4);
        assert!(
            logs.iter()
                .all(|log| !log.ping_pending && log.output.is_none())
        );
        assert_eq!(
            excluded.statuses(laravel::now().timestamp()).await.unwrap()[0].health,
            Health::Healthy
        );
        assert!(
            excluded
                .set_ping_url("probe", Some("http://127.0.0.1:1/ping"))
                .await
                .is_err()
        );
        assert!(
            excluded.tasks().await.unwrap()[0]
                .registered_on_oh_dear_at
                .is_none()
        );
    })
    .await;
}

#[tokio::test]
async fn explicit_remote_commands_verify_and_register_missing_without_replacement() {
    use serde_json::json;
    let (base, server) = http_server(|base| {
        vec![
            (200, json!({"id": 42})),
            (
                200,
                json!({"name":"probe", "ping_url":format!("{base}/unused"), "uuid":"fixture-uuid"}),
            ),
        ]
    })
    .await;
    let directory = tempfile::tempdir().unwrap();
    let client = OhDear::new(&format!("{base}/api"), "fixture-token")
        .unwrap()
        .ping_endpoint(&format!("{base}/custom-ping"))
        .unwrap();
    let monitor = ScheduleMonitor::new([
        MonitoredTask::new("probe", "0 * * * *").unwrap(),
        MonitoredTask::new("local", "0 * * * *")
            .unwrap()
            .monitor_at_oh_dear(false),
    ])
    .unwrap()
    .oh_dear(client);
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    initialize(&app, "2026-11-30T12:00:00Z").await;
    app.command("schedule-monitor:verify --oh-dear 42")
        .await
        .assert_successful();
    app.command("schedule-monitor:sync --keep-old --oh-dear 42")
        .await
        .assert_successful();
    app.command("schedule-monitor:sync --keep-old --oh-dear 42")
        .await
        .assert_successful();
    app.scope(async || {
        let states = monitor.tasks().await.unwrap();
        assert!(
            states
                .iter()
                .find(|state| state.name == "probe")
                .unwrap()
                .registered_on_oh_dear_at
                .is_some()
        );
        let url: Option<String> = laravel::db::table("monitored_scheduled_tasks")
            .filter(laravel::db::col("name").eq("probe"))
            .select(["ping_url"])
            .first()
            .await
            .unwrap();
        assert_eq!(url.unwrap(), format!("{base}/custom-ping/fixture-uuid"));
        assert!(OhDear::new(&base, "").unwrap().verify(42).await.is_err());
        assert!(
            OhDear::new(&base, "fixture-token")
                .unwrap()
                .verify(0)
                .await
                .is_err()
        );
    })
    .await;
    let requests = tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].0.starts_with("GET /api/monitors/42 "));
    assert!(
        requests[1]
            .0
            .starts_with("POST /api/monitors/42/cron-checks ")
    );
    assert_eq!(requests[1].1["name"], "probe");
}

#[derive(Clone, Debug, laravel::queue::Queueable)]
struct CustomPing {
    log_id: i64,
}

#[laravel::queue::job(name = "monitor-tests.custom-ping", tries = 7, queue = "type-default")]
impl CustomPing {
    async fn handle(
        self,
        monitor: Inject<ScheduleMonitor>,
        client: Inject<OhDear>,
        marker: Inject<Fails>,
    ) -> laravel::Result<()> {
        client.ping(&monitor, self.log_id).await?;
        marker.0.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn native_database_worker_delivers_default_and_overridden_ping_jobs_on_configured_queue() {
    use laravel::db::{self, col};
    for custom in [false, true] {
        let (base, server) =
            http_server(|_| vec![(200, serde_json::json!({})), (200, serde_json::json!({}))]).await;
        let directory = tempfile::tempdir().unwrap();
        let marker = Fails::default();
        let monitor = monitor("probe", "* * * * *", 5)
            .oh_dear(OhDear::new(&base, "unused").unwrap())
            .send_starting_ping(true);
        let monitor = if custom {
            monitor.ping_job(|log_id| CustomPing { log_id })
        } else {
            monitor.queue_pings()
        };
        let connection = ConnectionConfig::new(format!(
            "sqlite://{}?mode=rwc",
            directory.path().join("monitor.sqlite").display()
        ));
        let policy = spatie_schedule_monitor::Config {
            retention_days: 0,
            ping_queue: Some("monitor-tests".into()),
            retry_delay: Duration::ZERO,
            ..Default::default()
        };
        let app = with_connection(
            connection,
            monitor.clone(),
            marker.clone(),
            policy,
            |schedule, registry| {
                registry
                    .register("probe", schedule.command("monitor:probe"))
                    .unwrap();
            },
        );
        initialize(&app, "2026-11-30T12:00:00Z").await;
        app.scope(async || {
            db::default_connection()
                .unwrap()
                .schema()
                .create("jobs", |table| {
                    table.id();
                    table.string("queue");
                    table.text("payload");
                    table.integer("attempts").default(0);
                    table.date_time("reserved_at").nullable();
                    table.date_time("available_at");
                    table.date_time("created_at");
                })
                .await
                .unwrap();
            monitor
                .set_ping_url("probe", Some(&format!("{base}/ping/probe")))
                .await
                .unwrap();
        })
        .await;
        app.command("schedule:run").await.assert_successful();
        app.scope(async || {
            let payloads: Vec<String> = db::table("jobs")
                .filter(col("queue").eq("monitor-tests"))
                .select(["payload"])
                .get()
                .await
                .unwrap();
            assert_eq!(payloads.len(), 2);
            let expected = if custom {
                "monitor-tests.custom-ping"
            } else {
                "schedule-monitor.ping"
            };
            assert!(payloads.iter().all(|payload| payload.contains(expected)));
            assert!(
                monitor
                    .logs("probe")
                    .await
                    .unwrap()
                    .iter()
                    .all(|log| log.ping_pending)
            );
            assert!(monitor.tasks().await.unwrap()[0].last_pinged_at.is_none());
        })
        .await;
        app.command("queue:work database --queue monitor-tests --stop-when-empty --sleep 0")
            .await
            .assert_successful();
        app.scope(async || {
            assert_eq!(db::table("jobs").count().await.unwrap(), 0);
            assert!(
                monitor
                    .logs("probe")
                    .await
                    .unwrap()
                    .iter()
                    .all(|log| !log.ping_pending)
            );
            assert!(monitor.tasks().await.unwrap()[0].last_pinged_at.is_some());
        })
        .await;
        assert_eq!(marker.0.load(Ordering::SeqCst), custom);
        let requests = tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
        assert!(requests[0].0.starts_with("POST /ping/probe/starting "));
        assert!(requests[1].0.starts_with("POST /ping/probe/finished "));
        assert_eq!(requests[1].1, serde_json::json!({"exit_code": 0}));
        assert!(
            requests
                .iter()
                .all(|(headers, _)| !headers.to_lowercase().contains("authorization:"))
        );
        at(&app, "2026-11-30T12:00:00.001Z");
        app.command("schedule-monitor:prune")
            .await
            .assert_successful();
        app.scope(async || {
            assert!(monitor.logs("probe").await.unwrap().is_empty());
            assert!(monitor.tasks().await.unwrap()[0].last_finished_at.is_some());
        })
        .await;
    }
}

#[tokio::test]
async fn native_schema_upgrade_is_additive_idempotent_and_preserves_existing_health_and_logs() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("probe", "* * * * *", 5);
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    initialize(&app, "2026-11-30T12:00:00Z").await;
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        let before = monitor.tasks().await.unwrap()[0].last_finished_at;
        let connection = laravel::db::default_connection().unwrap();
        connection
            .schema()
            .alter("monitored_scheduled_tasks", |table| {
                table.drop_column("last_pinged_at");
                table.drop_column("registered_on_oh_dear_at");
            })
            .await
            .unwrap();
        connection
            .schema()
            .alter("monitored_scheduled_task_log_items", |table| {
                table.drop_column("output");
            })
            .await
            .unwrap();
        monitor.migrate().await.unwrap();
        monitor.migrate().await.unwrap();
        assert_eq!(monitor.tasks().await.unwrap()[0].last_finished_at, before);
        assert_eq!(monitor.logs("probe").await.unwrap().len(), 2);
    })
    .await;
}

#[laravel::model::model(table = "monitored_scheduled_tasks", hooks)]
struct ApplicationTask {
    #[key]
    name: String,
    running: bool,
    last_started_at: Option<i64>,
    last_finished_at: Option<i64>,
    last_failed_at: Option<i64>,
    last_skipped_at: Option<i64>,
    last_completed_at: Option<i64>,
    last_result: Option<String>,
    policy_applied: bool,
}

impl laravel::model::Hooks for ApplicationTask {
    async fn updating(&mut self, _: &laravel::model::Changes<Self>) -> laravel::Result<()> {
        self.policy_applied = true;
        Ok(())
    }
}

#[laravel::model::model(table = "monitored_scheduled_task_log_items", hooks)]
struct ApplicationLog {
    id: i64,
    task_name: String,
    kind: String,
    #[column("created_at")]
    event_at: i64,
    runtime_ms: Option<i64>,
    exit_code: Option<i32>,
    failure_message: Option<String>,
    output: Option<String>,
    ping_pending: bool,
}

impl laravel::model::Hooks for ApplicationLog {
    async fn creating(log: &mut laravel::model::Draft<Self>) -> laravel::Result<()> {
        log.set(Self::output, Some("application model policy".to_owned()));
        Ok(())
    }
}

#[derive(Debug)]
struct ApplicationModels;

impl spatie_schedule_monitor::MonitorStore for ApplicationModels {
    fn migrate<'a>(
        &'a self,
        monitor: &'a ScheduleMonitor,
    ) -> spatie_schedule_monitor::StoreFuture<'a, ()> {
        Box::pin(async move {
            spatie_schedule_monitor::DatabaseStore
                .migrate(monitor)
                .await?;
            let connection = laravel::db::default_connection()?;
            if !connection
                .schema()
                .has_column("monitored_scheduled_tasks", "policy_applied")
                .await?
            {
                connection
                    .schema()
                    .alter("monitored_scheduled_tasks", |table| {
                        table.boolean("policy_applied").default(false);
                    })
                    .await?;
            }
            Ok(())
        })
    }

    fn record<'a>(
        &'a self,
        monitor: &'a ScheduleMonitor,
        log: spatie_schedule_monitor::NewLog<'a>,
    ) -> spatie_schedule_monitor::StoreFuture<'a, i64> {
        Box::pin(async move {
            laravel::db::transaction(async |_| {
                let mut task = ApplicationTask::find(log.task_name)
                    .await?
                    .ok_or_else(|| std::io::Error::other("sync first"))?;
                let now = laravel::now().timestamp().as_millisecond();
                let ping = log.ping
                    && spatie_schedule_monitor::DatabaseStore
                        .ping_url(monitor, log.task_name)
                        .await?
                        .is_some();
                let saved = ApplicationLog::create()
                    .task_name(log.task_name)
                    .kind(log.kind)
                    .event_at(now)
                    .runtime_ms(log.runtime_ms)
                    .exit_code(log.exit_code)
                    .failure_message(log.failure_message.map(str::to_owned))
                    .output(log.output.map(str::to_owned))
                    .ping_pending(ping)
                    .await?;
                let update = task.update();
                let update = match log.kind {
                    "starting" => update.last_started_at(Some(now)).running(true),
                    "finished" => update
                        .last_finished_at(Some(now))
                        .last_completed_at(Some(now))
                        .last_result(Some("finished".to_owned()))
                        .running(false),
                    "failed" => update
                        .last_failed_at(Some(now))
                        .last_completed_at(Some(now))
                        .last_result(Some("failed".to_owned()))
                        .running(false),
                    _ => update.last_skipped_at(Some(now)),
                };
                update.await?;
                Ok(saved.id)
            })
            .await
        })
    }
}

#[tokio::test]
async fn custom_task_and_log_models_run_native_hooks_and_persist_real_scheduler_results() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = monitor("probe", "* * * * *", 5).store(ApplicationModels);
    let fails = Fails::default();
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        fails.clone(),
    );
    initialize(&app, "2026-11-30T12:00:00Z").await;
    app.command("schedule:run").await.assert_successful();
    fails.0.store(true, Ordering::SeqCst);
    at(&app, "2026-11-30T12:01:00Z");
    app.command("schedule:run").await.assert_exit_code(1);
    app.scope(async || {
        assert!(
            ApplicationTask::find("probe")
                .await
                .unwrap()
                .unwrap()
                .policy_applied
        );
        let logs = monitor.logs("probe").await.unwrap();
        assert_eq!(
            logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
            ["starting", "finished", "starting", "failed"]
        );
        assert!(
            logs.iter()
                .all(|log| log.output.as_deref() == Some("application model policy"))
        );
        assert_eq!(
            monitor.statuses(laravel::now().timestamp()).await.unwrap()[0].health,
            Health::Failed
        );
        assert!(monitor.tasks().await.unwrap()[0].last_finished_at.is_some());
    })
    .await;
}

#[tokio::test]
async fn a_zoned_inflight_task_is_running_then_late_and_only_finishes_after_its_body_completes() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = ScheduleMonitor::new([MonitoredTask::new("crawl", "0 3 * * 1")
        .unwrap()
        .timezone("Europe/Brussels")
        .unwrap()
        .grace_minutes(45)])
    .unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let app = with_schedule(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
        {
            let entered = entered.clone();
            let release = release.clone();
            move |schedule, registry| {
                registry
                    .register(
                        "crawl",
                        schedule.call(move || {
                            let entered = entered.clone();
                            let release = release.clone();
                            async move {
                                entered.notify_one();
                                release.notified().await;
                            }
                        }),
                    )
                    .unwrap()
                    .without_overlapping();
            }
        },
    );
    initialize(&app, "2026-11-30T02:00:00Z").await;
    let run = tokio::spawn({
        let app = app.clone();
        async move { app.command("schedule:run").await }
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    app.scope(async || {
        assert_eq!(monitor.logs("crawl").await.unwrap().len(), 1);
        assert_eq!(
            monitor
                .statuses("2026-11-30T02:45:00Z".parse().unwrap())
                .await
                .unwrap()[0]
                .health,
            Health::Running
        );
        assert_eq!(
            monitor
                .statuses("2026-11-30T02:45:00.001Z".parse().unwrap())
                .await
                .unwrap()[0]
                .health,
            Health::Late
        );
    })
    .await;
    // Another native run sees the real overlap lock, emits skipped, and cannot fake completion.
    app.command("schedule:run").await.assert_successful();
    app.scope(async || assert_eq!(monitor.logs("crawl").await.unwrap()[1].kind, "skipped"))
        .await;
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), run)
        .await
        .unwrap()
        .unwrap()
        .assert_successful();
    app.scope(async || {
        let logs = monitor.logs("crawl").await.unwrap();
        assert_eq!(
            logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
            ["starting", "skipped", "finished"]
        );
        assert_eq!(
            monitor
                .statuses("2026-11-30T02:00:00Z".parse().unwrap())
                .await
                .unwrap()[0]
                .health,
            Health::Healthy
        );
    })
    .await;
}

#[tokio::test]
async fn brussels_commands_keep_local_hours_in_winter_and_summer_without_phantom_deadlines() {
    for (expression, winter, summer) in [
        ("0 0 * * *", "2026-01-04T23:00:00Z", "2026-07-05T22:00:00Z"),
        ("0 1 * * *", "2026-01-05T00:00:00Z", "2026-07-05T23:00:00Z"),
        ("0 3 * * *", "2026-01-05T02:00:00Z", "2026-07-06T01:00:00Z"),
        ("30 3 * * *", "2026-01-05T02:30:00Z", "2026-07-06T01:30:00Z"),
        (
            "0 4,16 * * *",
            "2026-01-05T03:00:00Z",
            "2026-07-06T02:00:00Z",
        ),
        (
            "0 4,16 * * *",
            "2026-01-05T15:00:00Z",
            "2026-07-06T14:00:00Z",
        ),
        ("0 2 * * 1", "2026-01-05T01:00:00Z", "2026-07-06T00:00:00Z"),
        ("0 * * * *", "2026-01-05T09:00:00Z", "2026-07-06T08:00:00Z"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let monitor = ScheduleMonitor::new([MonitoredTask::new("probe", expression)
            .unwrap()
            .timezone("Europe/Brussels")
            .unwrap()])
        .unwrap();
        let app = application(
            &directory.path().join("monitor.sqlite"),
            monitor.clone(),
            Fails::default(),
        );
        initialize(&app, winter).await;
        for due in [winter, summer] {
            at(&app, due);
            app.command("schedule:run").await.assert_successful();
            let due = due.parse::<Timestamp>().unwrap().as_millisecond();
            let idle = Timestamp::from_millisecond(
                due + if expression == "0 * * * *" {
                    7 * 60_000
                } else {
                    3_600_000
                },
            )
            .unwrap();
            app.travel_to(idle);
            app.command("schedule:run").await.assert_successful();
            app.scope(async || {
                let status = monitor.statuses(idle).await.unwrap().remove(0);
                assert_eq!(status.health, Health::Healthy, "{expression}");
                assert!(status.next_due_at > idle.as_millisecond());
            })
            .await;
        }
        app.scope(async || {
            let logs = monitor.logs("probe").await.unwrap();
            assert_eq!(
                logs.iter().filter(|log| log.kind == "finished").count(),
                2,
                "{expression}"
            );
            assert_eq!(logs.len(), 4, "carrier skips must not pollute history");
            assert_eq!(
                monitor.tasks().await.unwrap()[0].timezone,
                "Europe/Brussels"
            );
            assert_eq!(monitor.cron_checks()[0].server_timezone, "Europe/Brussels");
        })
        .await;
    }
}

#[tokio::test]
async fn zoned_daily_gap_is_skipped_and_fold_expects_both_real_occurrences() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = ScheduleMonitor::new([MonitoredTask::new("probe", "30 2 * * *")
        .unwrap()
        .timezone("Europe/Brussels")
        .unwrap()
        .grace_minutes(45)])
    .unwrap();
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    initialize(&app, "2026-03-28T01:30:00Z").await;
    app.command("schedule:run").await.assert_successful();
    // March 29 has no 02:30 wall time: do not shift it to 03:30.
    at(&app, "2026-03-29T01:30:00Z");
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        let status = monitor
            .statuses("2026-03-29T23:00:00Z".parse().unwrap())
            .await
            .unwrap()
            .remove(0);
        assert_eq!(status.health, Health::Healthy);
        assert_eq!(
            status.next_due_at,
            "2026-03-30T00:30:00Z"
                .parse::<Timestamp>()
                .unwrap()
                .as_millisecond()
        );
        assert_eq!(monitor.logs("probe").await.unwrap().len(), 2);
    })
    .await;
    at(&app, "2026-03-30T00:30:00Z");
    app.command("schedule:run").await.assert_successful();

    at(&app, "2026-10-25T00:30:00Z");
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        let deadline: Timestamp = "2026-10-25T02:15:00Z".parse().unwrap();
        let status = monitor.statuses(deadline).await.unwrap().remove(0);
        assert_eq!(
            status.next_due_at,
            "2026-10-25T01:30:00Z"
                .parse::<Timestamp>()
                .unwrap()
                .as_millisecond()
        );
        assert_eq!(status.deadline_at, deadline.as_millisecond());
        assert_eq!(status.health, Health::Healthy);
        assert_eq!(
            monitor
                .statuses("2026-10-25T02:15:00.001Z".parse().unwrap())
                .await
                .unwrap()[0]
                .health,
            Health::Late
        );
    })
    .await;
    at(&app, "2026-10-25T01:30:00Z");
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        let logs = monitor.logs("probe").await.unwrap();
        assert_eq!(logs.iter().filter(|log| log.kind == "finished").count(), 4);
        let status = monitor
            .statuses("2026-10-25T02:15:00.001Z".parse().unwrap())
            .await
            .unwrap()
            .remove(0);
        assert_eq!(status.health, Health::Healthy);
        assert_eq!(
            status.next_due_at,
            "2026-10-26T01:30:00Z"
                .parse::<Timestamp>()
                .unwrap()
                .as_millisecond()
        );
    })
    .await;
}

#[tokio::test]
async fn missed_local_daily_and_weekly_deadlines_survive_dst_and_later_periods() {
    for (expression, last_success, due, deadline, later) in [
        (
            "0 0 * * *",
            "2026-03-28T23:00:00Z",
            "2026-03-29T22:00:00Z",
            "2026-03-29T22:45:00Z",
            "2026-03-31T12:00:00Z",
        ),
        (
            "0 0 * * *",
            "2026-10-24T22:00:00Z",
            "2026-10-25T23:00:00Z",
            "2026-10-25T23:45:00Z",
            "2026-10-27T12:00:00Z",
        ),
        (
            "0 2 * * 1",
            "2026-03-23T01:00:00Z",
            "2026-03-30T00:00:00Z",
            "2026-03-30T00:45:00Z",
            "2026-04-07T12:00:00Z",
        ),
        (
            "0 2 * * 1",
            "2026-10-19T00:00:00Z",
            "2026-10-26T01:00:00Z",
            "2026-10-26T01:45:00Z",
            "2026-11-03T12:00:00Z",
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let monitor = ScheduleMonitor::new([MonitoredTask::new("probe", expression)
            .unwrap()
            .timezone("Europe/Brussels")
            .unwrap()
            .grace_minutes(45)])
        .unwrap();
        let path = directory.path().join("monitor.sqlite");
        let app = application(&path, monitor.clone(), Fails::default());
        initialize(&app, last_success).await;
        app.command("schedule:run").await.assert_successful();
        drop(app);
        let app = application(&path, monitor.clone(), Fails::default());
        app.scope(async || {
            let boundary: Timestamp = deadline.parse().unwrap();
            let status = monitor.statuses(boundary).await.unwrap().remove(0);
            assert_eq!(
                status.next_due_at,
                due.parse::<Timestamp>().unwrap().as_millisecond()
            );
            assert_eq!(status.deadline_at, boundary.as_millisecond());
            assert_eq!(status.health, Health::Healthy);
            assert_eq!(
                monitor
                    .statuses(Timestamp::from_millisecond(boundary.as_millisecond() + 1).unwrap())
                    .await
                    .unwrap()[0]
                    .health,
                Health::Late
            );
            let missed = monitor
                .statuses(later.parse().unwrap())
                .await
                .unwrap()
                .remove(0);
            assert_eq!(missed.health, Health::Late);
            assert_eq!(missed.next_due_at, status.next_due_at);
        })
        .await;
    }
}

#[tokio::test]
async fn zoned_grace_is_elapsed_time_across_a_clock_change_and_offsets_need_not_be_whole_hours() {
    for (zone, expression, due, deadline) in [
        (
            "Europe/Brussels",
            "30 1 * * *",
            "2026-03-29T00:30:00Z",
            "2026-03-29T02:30:00Z",
        ),
        (
            "Europe/Brussels",
            "30 2 * * *",
            "2026-10-25T00:30:00Z",
            "2026-10-25T02:30:00Z",
        ),
        (
            "Asia/Kathmandu",
            "0 0 * * *",
            "2026-07-05T18:15:00Z",
            "2026-07-05T20:15:00Z",
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let monitor = ScheduleMonitor::new([MonitoredTask::new("probe", expression)
            .unwrap()
            .timezone(zone)
            .unwrap()
            .grace_minutes(120)])
        .unwrap();
        let app = application(
            &directory.path().join("monitor.sqlite"),
            monitor.clone(),
            Fails::default(),
        );
        initialize(&app, due).await;
        app.scope(async || {
            let boundary: Timestamp = deadline.parse().unwrap();
            let status = monitor.statuses(boundary).await.unwrap().remove(0);
            assert_eq!(
                status.next_due_at,
                due.parse::<Timestamp>().unwrap().as_millisecond()
            );
            assert_eq!(status.deadline_at, boundary.as_millisecond());
            assert_eq!(status.health, Health::Healthy);
            assert_eq!(
                monitor
                    .statuses(Timestamp::from_millisecond(boundary.as_millisecond() + 1).unwrap())
                    .await
                    .unwrap()[0]
                    .health,
                Health::Late
            );
        })
        .await;
        app.command("schedule:run").await.assert_successful();
        app.scope(async || assert_eq!(monitor.logs("probe").await.unwrap()[1].kind, "finished"))
            .await;
    }
}

#[tokio::test]
async fn local_three_oclock_tasks_do_not_run_during_the_repeated_two_oclock_hour() {
    let directory = tempfile::tempdir().unwrap();
    let monitor = ScheduleMonitor::new([
        MonitoredTask::new("backup", "0 3 * * *")
            .unwrap()
            .timezone("Europe/Brussels")
            .unwrap(),
        MonitoredTask::new("assets", "30 3 * * *")
            .unwrap()
            .timezone("Europe/Brussels")
            .unwrap(),
    ])
    .unwrap();
    let app = application(
        &directory.path().join("monitor.sqlite"),
        monitor.clone(),
        Fails::default(),
    );
    initialize(&app, "2026-10-25T00:00:00Z").await;
    for instant in [
        "2026-10-25T00:00:00Z",
        "2026-10-25T00:30:00Z",
        "2026-10-25T01:00:00Z",
        "2026-10-25T01:30:00Z",
    ] {
        at(&app, instant);
        app.command("schedule:run").await.assert_successful();
    }
    app.scope(async || {
        assert!(monitor.logs("backup").await.unwrap().is_empty());
        assert!(monitor.logs("assets").await.unwrap().is_empty());
        let statuses = monitor
            .statuses("2026-10-25T01:59:00Z".parse().unwrap())
            .await
            .unwrap();
        assert!(
            statuses
                .iter()
                .all(|status| status.health == Health::Healthy)
        );
    })
    .await;
    for instant in ["2026-10-25T02:00:00Z", "2026-10-25T02:30:00Z"] {
        at(&app, instant);
        app.command("schedule:run").await.assert_successful();
    }
    app.scope(async || {
        for name in ["backup", "assets"] {
            let logs = monitor.logs(name).await.unwrap();
            assert_eq!(
                logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
                ["starting", "finished"]
            );
        }
    })
    .await;
}

#[tokio::test]
async fn pinned_php_dst_cases_follow_literal_blog_schedule_times() {
    #[derive(serde::Deserialize)]
    struct Fixture {
        timezone: String,
        cases: Vec<Case>,
    }
    #[derive(serde::Deserialize)]
    struct Case {
        expression: String,
        instant: String,
        literal_due: bool,
        php_due: bool,
    }
    let fixture: Fixture =
        serde_json::from_str(include_str!("fixtures/timezone-php-3.6.1.json")).unwrap();
    for case in fixture.cases {
        let directory = tempfile::tempdir().unwrap();
        let monitor = ScheduleMonitor::new([MonitoredTask::new("probe", &case.expression)
            .unwrap()
            .timezone(&fixture.timezone)
            .unwrap()
            .grace_minutes(45)])
        .unwrap();
        let app = application(
            &directory.path().join("monitor.sqlite"),
            monitor.clone(),
            Fails::default(),
        );
        initialize(&app, &case.instant).await;
        app.scope(async || {
            let now: Timestamp = case.instant.parse().unwrap();
            let status = monitor.statuses(now).await.unwrap().remove(0);
            assert_eq!(
                status.next_due_at == now.as_millisecond(),
                case.literal_due,
                "{} at {}",
                case.expression,
                case.instant
            );
            assert_eq!(status.deadline_at, status.next_due_at + 45 * 60_000);
        })
        .await;
        app.command("schedule:run").await.assert_successful();
        app.scope(async || {
            let logs = monitor.logs("probe").await.unwrap();
            assert_eq!(
                logs.len(),
                if case.literal_due { 2 } else { 0 },
                "{} at {}; pinned PHP due={}",
                case.expression,
                case.instant,
                case.php_due
            );
            if case.literal_due {
                assert_eq!(logs[1].kind, "finished");
                assert_eq!(logs[1].exit_code, Some(0));
            }
        })
        .await;
    }
}
