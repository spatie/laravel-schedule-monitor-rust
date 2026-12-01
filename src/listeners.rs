use laravel::schedule::{
    TaskResult,
    events::{
        ScheduledTaskFailed, ScheduledTaskFinished, ScheduledTaskSkipped, ScheduledTaskStarting,
    },
};
use laravel::{container::Inject, event::Event};

use crate::{NewLog, ScheduleMonitor, storage};

async fn record(monitor: &ScheduleMonitor, log: NewLog<'_>) -> laravel::Result<()> {
    let id = monitor.store.record(monitor, log).await?;
    if log.ping
        && let Some(job) = &monitor.ping_job
        && !monitor
            .store
            .pending_pings(monitor, 1, Some(id))
            .await?
            .is_empty()
    {
        job.dispatch(id).await?;
    }
    Ok(())
}

pub(crate) async fn starting(
    event: Event<ScheduledTaskStarting>,
    monitor: Inject<ScheduleMonitor>,
) -> laravel::Result<()> {
    if let Some(definition) = monitor.definition(&event.task)? {
        record(
            &monitor,
            NewLog {
                task_name: &event.task.name,
                kind: "starting",
                runtime_ms: None,
                exit_code: None,
                failure_message: None,
                output: None,
                ping: monitor.send_starting_ping && definition.monitor_at_oh_dear,
            },
        )
        .await?;
    }
    Ok(())
}

async fn terminal(
    monitor: &ScheduleMonitor,
    result: &TaskResult,
    kind: &str,
) -> laravel::Result<()> {
    let Some(definition) = monitor.definition(&result.task)? else {
        return Ok(());
    };
    let output = if definition.store_output {
        match &result.output {
            Some(file) => Some(file.text().await?),
            None => None,
        }
    } else {
        None
    };
    let message = result.error.as_ref().map(ToString::to_string);
    record(
        monitor,
        NewLog {
            task_name: &result.task.name,
            kind,
            runtime_ms: Some(i64::try_from(result.duration.as_millis())?),
            exit_code: result.exit_code,
            failure_message: message.as_deref(),
            output: output.as_deref(),
            ping: definition.monitor_at_oh_dear,
        },
    )
    .await
}

pub(crate) async fn finished(
    event: Event<ScheduledTaskFinished>,
    monitor: Inject<ScheduleMonitor>,
) -> laravel::Result<()> {
    // The native scheduler emits Finished then Failed for a failure, including hook failures.
    if event.result.succeeded() {
        terminal(&monitor, &event.result, "finished").await?;
    }
    Ok(())
}

pub(crate) async fn failed(
    event: Event<ScheduledTaskFailed>,
    monitor: Inject<ScheduleMonitor>,
) -> laravel::Result<()> {
    terminal(&monitor, &event.result, "failed").await
}

pub(crate) async fn skipped(
    event: Event<ScheduledTaskSkipped>,
    monitor: Inject<ScheduleMonitor>,
) -> laravel::Result<()> {
    if let Some(definition) = monitor.definition(&event.task)?
        && (definition.timezone == "UTC" || definition.is_due(storage::now_ms())?)
    {
        // Carrier minutes outside the local cron are not missed or skipped occurrences.
        record(
            &monitor,
            NewLog {
                task_name: &event.task.name,
                kind: "skipped",
                runtime_ms: None,
                exit_code: None,
                failure_message: None,
                output: None,
                ping: false,
            },
        )
        .await?;
    }
    Ok(())
}
