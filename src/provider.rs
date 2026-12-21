use laravel::foundation::ServiceProvider;
use spatie_package_tools::Package;

use crate::{
    Config, ScheduleMonitor, commands,
    listeners::{failed, finished, skipped, starting},
};

/// Register native listeners, injectable state, typed policy defaults and console commands.
/// Does not migrate, synchronize, schedule work, contact Oh Dear or enable ping dispatch.
pub fn service_provider(monitor: ScheduleMonitor) -> impl ServiceProvider {
    Package::<ScheduleMonitor>::new("schedule-monitor")
        .config_defaults(Config::default())
        .command::<commands::Sync>()
        .command::<commands::List>()
        .command::<commands::Verify>()
        .command::<commands::Prune>()
        .register(move |app| {
            app.instance(monitor.clone());
            if let Some(client) = &monitor.oh_dear {
                app.instance(client.clone());
            }
            app.events().listen(starting);
            app.events().listen(finished);
            app.events().listen(failed);
            app.events().listen(skipped);
        })
}
