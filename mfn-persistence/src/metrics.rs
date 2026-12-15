use crate::{Journal, Result};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct JournalMetrics {
    pub in_flight_events: usize,
    pub in_flight_bytes: usize,
    pub receipt_count: usize,
    pub committed_sequence: u64,
    pub admitted_sequence: u64,
    pub admission_paused: bool,
    pub writer_failed: bool,
    pub admission_closed: bool,
    pub writer_stopped: bool,
}

impl Journal {
    pub fn metrics(&self) -> Result<JournalMetrics> {
        self.metrics_until(std::time::Instant::now() + std::time::Duration::from_secs(5))
    }

    pub fn metrics_until(&self, deadline: std::time::Instant) -> Result<JournalMetrics> {
        let state = self.shared.lock_until(deadline)?;
        Ok(JournalMetrics {
            in_flight_events: state.events,
            in_flight_bytes: state.bytes,
            receipt_count: state.ledger.len(),
            committed_sequence: state.committed_sequence,
            admitted_sequence: state.next_sequence - 1,
            admission_paused: state.paused,
            admission_closed: state.closing,
            writer_stopped: state.done,
            writer_failed: state.failed
                || self
                    .storage_failed
                    .load(std::sync::atomic::Ordering::Acquire),
        })
    }
}

impl Journal {
    pub fn latest_checkpoint(&self) -> Result<Option<crate::Snapshot>> {
        Ok(self
            .catalog
            .lock()
            .map_err(|_| crate::PersistenceError::Poisoned)?
            .body
            .snapshot
            .clone())
    }
}
