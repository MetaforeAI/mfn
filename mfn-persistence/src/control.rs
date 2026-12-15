use super::{Journal, PersistenceError, Result};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitBoundary {
    pub store_generation: Uuid,
    pub sequence: u64,
}

impl Journal {
    pub fn pause_writes(&self) -> Result<()> {
        self.pause_writes_until(Instant::now() + Duration::from_secs(5))
    }

    pub fn resume_writes(&self) -> Result<()> {
        self.resume_writes_until(Instant::now() + Duration::from_secs(5))
    }

    pub fn pause_writes_until(&self, deadline: Instant) -> Result<()> {
        self.set_paused(true, deadline)
    }
    pub fn resume_writes_until(&self, deadline: Instant) -> Result<()> {
        self.set_paused(false, deadline)
    }

    fn set_paused(&self, paused: bool, deadline: Instant) -> Result<()> {
        let mut state = self.shared.lock_until(deadline)?;
        if state.failed
            || self
                .storage_failed
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(PersistenceError::WriterFailed);
        }
        if state.closing {
            return Err(PersistenceError::Closed);
        }
        super::state::check_deadline(deadline)?;
        state.paused = paused;
        Ok(())
    }
}

impl Journal {
    /// Capture and await one fixed watermark. Async callers never block on the
    /// admission mutex, including the initial capture and timeout fallback.
    pub async fn flush(&self, timeout: Duration) -> Result<CommitBoundary> {
        let deadline = tokio::time::Instant::now() + timeout;
        let target = self.capture_watermark(deadline).await?;
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Err(PersistenceError::BarrierTimeout);
            }
            let notified = self.shared.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let progress = self.at_barrier(target)?;
            if progress == Some(true) {
                return Ok(CommitBoundary {
                    store_generation: self.generation,
                    sequence: target,
                });
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(PersistenceError::BarrierTimeout);
            }
            tokio::select! {
                _ = &mut notified => {},
                _ = tokio::time::sleep(Duration::from_millis(1)), if progress.is_none() => {},
                _ = tokio::time::sleep_until(deadline) => {},
            }
        }
    }

    async fn capture_watermark(&self, deadline: tokio::time::Instant) -> Result<u64> {
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Err(PersistenceError::BarrierTimeout);
            }
            if let Some(state) = self.shared.try_lock()? {
                return Ok(state.next_sequence - 1);
            }
            tokio::time::sleep_until(
                deadline.min(tokio::time::Instant::now() + Duration::from_millis(1)),
            )
            .await;
        }
    }
}

impl Journal {
    fn at_barrier(&self, sequence: u64) -> Result<Option<bool>> {
        let Some(state) = self.shared.try_lock()? else {
            return Ok(None);
        };
        if state.failed
            || self
                .storage_failed
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(PersistenceError::WriterFailed);
        }
        Ok(Some(state.committed_sequence >= sequence))
    }
}
