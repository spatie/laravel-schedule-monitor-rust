use std::{fmt, sync::Arc};

use laravel::{
    container::Inject,
    queue::{Job, Queueable},
};

use crate::{Config, OhDear, ScheduleMonitor, StoreFuture};

/// Native queue job for one persisted outbox entry. Missing, disabled or expired entries are safe.
#[derive(Clone, Debug, Queueable)]
pub struct PingOhDearJob {
    /// Identifier returned by the configured store when the native event was persisted.
    pub log_id: i64,
}

#[laravel::queue::job(name = "schedule-monitor.ping", tries = 3, backoff = 10.seconds())]
impl PingOhDearJob {
    async fn handle(
        self,
        monitor: Inject<ScheduleMonitor>,
        client: Inject<OhDear>,
    ) -> laravel::Result<()> {
        client.ping(&monitor, self.log_id).await?;
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct PingJobFactory(Arc<dyn Fn(i64) -> StoreFuture<'static, ()> + Send + Sync>);

impl PingJobFactory {
    pub(crate) fn new<J: Job>(factory: impl Fn(i64) -> J + Send + Sync + 'static) -> Self {
        Self(Arc::new(move |id| {
            let mut dispatch = laravel::queue::dispatch(factory(id));
            if let Some(queue) = &laravel::config().section::<Config>().ping_queue {
                dispatch = dispatch.on_queue(queue.clone());
            }
            Box::pin(async move {
                dispatch.await?;
                Ok(())
            })
        }))
    }

    pub(crate) async fn dispatch(&self, id: i64) -> laravel::Result<()> {
        (self.0)(id).await
    }
}

impl fmt::Debug for PingJobFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PingJobFactory").finish_non_exhaustive()
    }
}
