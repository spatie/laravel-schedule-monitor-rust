use serde::Serialize;

/// Health of one explicitly registered task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Health {
    /// No failed run or missed deadline is outstanding.
    Healthy,
    /// A task started and has not completed, and is still within its grace period.
    Running,
    /// The latest failed run has not been followed by success.
    Failed,
    /// An expected successful completion missed its deadline.
    Late,
}

/// A persisted task's health and next expected successful completion, in UTC epoch milliseconds.
#[derive(Clone, Debug, Serialize)]
pub struct TaskStatus {
    /// Stable task name.
    pub name: String,
    /// Evaluated health.
    pub health: Health,
    /// First expected run after the last success or registration.
    pub next_due_at: i64,
    /// That run's due time plus its grace period.
    pub deadline_at: i64,
}
