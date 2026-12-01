/// Invalid monitor registration. Database and listener operations use `laravel::Result`.
#[derive(Debug, thiserror::Error)]
pub enum RegistrationError {
    /// The name is empty or is already registered.
    #[error("empty or duplicate monitored task name: {0}")]
    InvalidName(String),
    /// The expression is not a valid five-field cron schedule.
    #[error("invalid cron expression: {0}")]
    InvalidCron(String),
    /// The task is not in the monitor's definitions.
    #[error("unknown monitored task: {0}")]
    UnknownTask(String),
    /// The timezone is not available in the IANA timezone database.
    #[error("unknown IANA timezone: {0}")]
    UnsupportedTimezone(String),
    /// Table names must be distinct, unqualified ASCII SQL identifiers of at most 46 bytes.
    #[error("invalid or duplicate monitor table name: {0}")]
    InvalidTableName(String),
    /// The task definition has not been synchronized to storage.
    #[error("monitored task {0} is not synchronized; run schedule-monitor:sync first")]
    NotSynchronized(String),
    /// The registered native task no longer uses its monitor's cron expression.
    #[error("native expression differs from monitor for task {0}")]
    ExpressionMismatch(String),
    /// An existing table is missing required monitor columns.
    #[error(
        "monitor table {0} has an incompatible schema; select separate table_names before migrate"
    )]
    IncompatibleSchema(String),
    /// A local-only task cannot receive remote pings.
    #[error("task {0} excludes remote monitoring")]
    RemoteMonitoringDisabled(String),
}
