use super::{PersistenceError, Result};
use std::time::Duration;

/// Queue budgets include queued and in-flight events, not only channel length.
#[derive(Debug, Clone)]
pub struct JournalConfig {
    pub owner: String,
    pub max_events: usize,
    pub max_bytes: usize,
    pub max_receipts: usize,
    pub batch_events: usize,
    pub batch_bytes: usize,
    pub group_delay: Duration,
}

impl Default for JournalConfig {
    fn default() -> Self {
        Self {
            owner: "journal".into(),
            max_events: 1_024,
            max_bytes: 64 * 1024 * 1024,
            max_receipts: 1_000_000,
            batch_events: 128,
            batch_bytes: 1024 * 1024,
            group_delay: Duration::from_millis(5),
        }
    }
}

impl JournalConfig {
    pub fn validate(&self) -> Result<()> {
        if ![
            "journal", "layer1", "layer2", "layer3", "layer4", "layer5", "control",
        ]
        .contains(&self.owner.as_str())
        {
            return Err(PersistenceError::Config("unknown storage owner"));
        }
        if self.max_events == 0 || self.max_bytes == 0 || self.max_receipts == 0 {
            return Err(PersistenceError::Config("zero admission budget"));
        }
        if self.batch_events == 0 || self.batch_events > self.max_events || self.batch_bytes == 0 {
            return Err(PersistenceError::Config("invalid batch budget"));
        }
        if self.group_delay.is_zero() || self.group_delay > Duration::from_secs(1) {
            return Err(PersistenceError::Config("group delay outside 0..1s"));
        }
        Ok(())
    }
}
