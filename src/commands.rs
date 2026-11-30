use laravel::console::{Console, clap};
use laravel::container::Inject;

use crate::{Health, ScheduleMonitor};

/// Synchronize the local schedule monitor definitions. Never changes external monitors.
#[derive(clap::Parser)]
#[command(name = "schedule-monitor:sync")]
pub(crate) struct Sync {
    /// Keep definitions and logs no longer in the registry.
    #[arg(long)]
    keep_old: bool,
}

#[laravel::console::command]
impl Sync {
    async fn handle(self, monitor: Inject<ScheduleMonitor>) -> laravel::Result<()> {
        monitor.sync(self.keep_old).await
    }
}

/// List monitored task health as JSON.
#[derive(clap::Parser)]
#[command(name = "schedule-monitor:list")]
pub(crate) struct List;

#[laravel::console::command]
impl List {
    async fn handle(
        self,
        console: &mut Console,
        monitor: Inject<ScheduleMonitor>,
    ) -> laravel::Result<()> {
        console.line(serde_json::to_string(
            &monitor.statuses(laravel::now().timestamp()).await?,
        )?);
        Ok(())
    }
}

/// Exit unsuccessfully if a monitored task failed or missed a deadline.
#[derive(clap::Parser)]
#[command(name = "schedule-monitor:verify")]
pub(crate) struct Verify;

#[laravel::console::command]
impl Verify {
    async fn handle(self, monitor: Inject<ScheduleMonitor>) -> laravel::Result<u8> {
        let statuses = monitor.statuses(laravel::now().timestamp()).await?;
        Ok(u8::from(statuses.iter().any(|task| {
            matches!(task.health, Health::Failed | Health::Late)
        })))
    }
}

/// Prune old event logs without deleting persisted health or pending pings.
#[derive(clap::Parser)]
#[command(name = "schedule-monitor:prune")]
pub(crate) struct Prune {
    /// Number of days of logs to retain.
    #[arg(long, default_value_t = 30)]
    days: u32,
}

#[laravel::console::command]
impl Prune {
    async fn handle(
        self,
        console: &mut Console,
        monitor: Inject<ScheduleMonitor>,
    ) -> laravel::Result<()> {
        console.line(monitor.prune(self.days).await?.to_string());
        Ok(())
    }
}
