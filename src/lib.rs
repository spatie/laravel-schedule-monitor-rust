#![doc = include_str!("../README.md")]

mod commands;
mod config;
mod error;
mod health;
mod jobs;
mod listeners;
mod monitor;
mod oh_dear;
mod provider;
mod storage;
mod store;
mod task;

pub use config::Config;
pub use error::RegistrationError;
pub use health::{Health, TaskStatus};
pub use jobs::PingOhDearJob;
pub use monitor::ScheduleMonitor;
pub use oh_dear::{CronCheck, OhDear, OhDearError, OhDearPingFailed, PingReport};
pub use provider::service_provider;
pub use storage::{LogItem, TaskState};
pub use store::{DatabaseStore, MonitorStore, NewLog, StoreFuture};
pub use task::MonitoredTask;

#[cfg(doctest)]
mod guide {
    include!(concat!(env!("OUT_DIR"), "/documentation.rs"));
}
