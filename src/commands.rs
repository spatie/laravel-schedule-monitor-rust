use laravel::console::{Console, clap};
use laravel::container::Inject;

use crate::{Config, Health, OhDear, ScheduleMonitor};

/// Synchronize local definitions. Remote writes require the explicit --oh-dear option.
#[derive(clap::Parser)]
#[command(name = "schedule-monitor:sync")]
pub(crate) struct Sync {
    /// Keep definitions and logs no longer in the registry.
    #[arg(long)]
    keep_old: bool,
    /// Also write this remote monitor. Without --keep-old this replaces its checks.
    #[arg(long)]
    oh_dear: Option<u64>,
}

#[laravel::console::command]
impl Sync {
    async fn handle(
        self,
        monitor: Inject<ScheduleMonitor>,
        console: &mut Console,
    ) -> laravel::Result<()> {
        monitor.sync(self.keep_old).await?;
        if let Some(id) = self.oh_dear {
            let client = laravel::resolve::<OhDear>().await?;
            if self.keep_old {
                client.register_missing(id, &monitor).await?;
            } else {
                client.sync(id, &monitor).await?;
            }
        }
        console.line("Schedule synchronized.");
        Ok(())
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
pub(crate) struct Verify {
    /// Also verify credentials/connectivity for this remote monitor with a read-only GET.
    #[arg(long)]
    oh_dear: Option<u64>,
}

#[laravel::console::command]
impl Verify {
    async fn handle(self, monitor: Inject<ScheduleMonitor>) -> laravel::Result<u8> {
        if let Some(id) = self.oh_dear {
            laravel::resolve::<OhDear>().await?.verify(id).await?;
        }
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
    #[arg(long)]
    days: Option<u32>,
}

#[laravel::console::command]
impl Prune {
    async fn handle(
        self,
        console: &mut Console,
        monitor: Inject<ScheduleMonitor>,
        policy: laravel::config::Section<Config>,
    ) -> laravel::Result<()> {
        console.line(
            monitor
                .prune(self.days.unwrap_or(policy.retention_days))
                .await?
                .to_string(),
        );
        Ok(())
    }
}
