use laravel::schedule::Task;

use crate::{RegistrationError, storage};

/// A named, minute-resolution schedule, defaulting to UTC and five minutes of grace.
#[derive(Clone, Debug)]
pub struct MonitoredTask {
    pub(crate) name: String,
    pub(crate) expression: String,
    pub(crate) timezone: String,
    pub(crate) grace_minutes: u32,
    pub(crate) monitor_at_oh_dear: bool,
    pub(crate) store_output: bool,
}

impl MonitoredTask {
    /// Validate a name and a five-field cron expression.
    ///
    /// # Errors
    /// Returns [`RegistrationError`] for an empty name or invalid cron expression.
    pub fn new(
        name: impl Into<String>,
        expression: impl Into<String>,
    ) -> Result<Self, RegistrationError> {
        let name = name.into();
        let expression = expression
            .into()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if name.trim().is_empty() {
            return Err(RegistrationError::InvalidName(name));
        }
        if expression.split_whitespace().count() != 5 {
            return Err(RegistrationError::InvalidCron(expression));
        }
        let task = Self {
            name,
            expression,
            timezone: "UTC".into(),
            grace_minutes: 5,
            monitor_at_oh_dear: true,
            store_output: false,
        };
        task.crontabs()?;
        Ok(task)
    }

    /// Set how many minutes after an expected run it may finish before becoming late.
    #[must_use]
    pub const fn grace_minutes(mut self, minutes: u32) -> Self {
        self.grace_minutes = minutes;
        self
    }

    /// Keep local health and logs but exclude this task from remote synchronization and pings.
    #[must_use]
    pub const fn monitor_at_oh_dear(mut self, enabled: bool) -> Self {
        self.monitor_at_oh_dear = enabled;
        self
    }

    /// Persist process output from the native task's configured output file. Disabled by default.
    /// Configure `send_output_to` on the native task; callbacks and queued jobs have no output file.
    /// Append-mode files include earlier output. Do not capture sensitive or unbounded output.
    #[must_use]
    pub const fn store_output(mut self, enabled: bool) -> Self {
        self.store_output = enabled;
        self
    }

    /// Stable name, also available to custom storage implementations.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The local cron expression, before any timezone carrier is applied.
    #[must_use]
    pub fn expression(&self) -> &str {
        &self.expression
    }

    /// The configured IANA timezone.
    #[must_use]
    pub fn timezone_name(&self) -> &str {
        &self.timezone
    }

    /// Completion grace in elapsed minutes.
    #[must_use]
    pub const fn grace_time_in_minutes(&self) -> u32 {
        self.grace_minutes
    }

    /// Interpret the expression in an IANA timezone instead of UTC.
    ///
    /// Nonexistent local minutes are skipped. Repeated local minutes are due at both real
    /// instants. Registration installs a native predicate, not another scheduler.
    ///
    /// # Errors
    /// Returns [`RegistrationError::UnsupportedTimezone`] for an unavailable IANA timezone.
    pub fn timezone(mut self, timezone: &str) -> Result<Self, RegistrationError> {
        cronexpr::jiff::tz::TimeZone::get(timezone)
            .map_err(|_| RegistrationError::UnsupportedTimezone(timezone.to_owned()))?;
        timezone.clone_into(&mut self.timezone);
        Ok(self)
    }

    /// Attach this validated definition to a native task without a fallible name lookup.
    ///
    /// Clone the same definition into [`crate::ScheduleMonitor::new`] to persist its events. Configure
    /// it fully before cloning. As with [`crate::ScheduleMonitor::register`], keep its name and cron
    /// unchanged afterwards; add native arguments, hooks and overlap locks normally.
    pub fn register<'a>(&self, task: &'a mut Task) -> &'a mut Task {
        task.name(&self.name).cron(self.native_expression());
        if self.timezone != "UTC" {
            let definition = self.clone();
            task.when(move || {
                let due = definition.is_due(storage::now_ms());
                async move { due }
            });
        }
        task
    }

    pub(crate) fn native_expression(&self) -> &str {
        if self.timezone == "UTC" {
            &self.expression
        } else {
            "* * * * *"
        }
    }

    pub(crate) fn is_due(&self, timestamp_ms: i64) -> laravel::Result<bool> {
        let timestamp = cronexpr::jiff::Timestamp::from_millisecond(timestamp_ms)?;
        for cron in self.crontabs()? {
            if cron.matches(timestamp)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn crontabs(&self) -> Result<Vec<cronexpr::Crontab>, RegistrationError> {
        let fields: Vec<_> = self.expression.split_whitespace().collect();
        let parse = |fields: &[&str]| {
            cronexpr::parse_crontab(&format!("{} {}", fields.join(" "), self.timezone))
                .map_err(|_| RegistrationError::InvalidCron(self.expression.clone()))
        };
        // The framework uses union semantics when both day fields are restricted.
        if fields[2] != "*" && fields[4] != "*" {
            let mut month_days = fields.clone();
            month_days[4] = "*";
            let mut week_days = fields;
            week_days[2] = "*";
            Ok(vec![parse(&month_days)?, parse(&week_days)?])
        } else {
            Ok(vec![parse(&fields)?])
        }
    }

    pub(crate) fn next_due(&self, after_ms: i64) -> laravel::Result<i64> {
        let after = cronexpr::jiff::Timestamp::from_millisecond(after_ms)?;
        self.crontabs()?
            .iter()
            .filter_map(|cron| cron.find_next(after).ok())
            .map(|next| next.timestamp().as_millisecond())
            .min()
            .ok_or_else(|| RegistrationError::InvalidCron(self.expression.clone()).into())
    }
}
