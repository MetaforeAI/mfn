use super::{state::State, Journal, PersistenceError, Result};
use mfn_core::v2::{OperationId, Receipt, ReceiptState};
use std::time::{Duration, Instant};

impl Journal {
    pub fn status(&self, id: OperationId) -> Result<Option<Receipt>> {
        self.status_until(id, Instant::now() + Duration::from_secs(5))
    }

    pub fn status_until(&self, id: OperationId, deadline: Instant) -> Result<Option<Receipt>> {
        let state = self.shared.lock_until(deadline)?;
        self.status_in(&state, id)
    }

    fn status_in(&self, state: &State, id: OperationId) -> Result<Option<Receipt>> {
        let mut receipt = state.ledger.get(&id).map(|entry| entry.receipt.clone());
        if let Some(receipt) = &mut receipt {
            if (state.failed
                || self
                    .storage_failed
                    .load(std::sync::atomic::Ordering::Acquire))
                && receipt.state == ReceiptState::Accepted
            {
                receipt.state = ReceiptState::Failed;
            }
            if expired(id) {
                receipt.state = ReceiptState::Expired;
            }
        }
        id.issued_at_us()?;
        Ok(receipt)
    }
}

impl Journal {
    /// Never block an async I/O worker on the admission mutex. Deadline cannot
    /// cancel accepted work; if its state cannot be inspected, retain identity
    /// and honestly return unknown rather than inventing accepted/committed.
    pub async fn await_commit(&self, receipt: &Receipt, timeout: Duration) -> Result<Receipt> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.shared.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let current = {
                self.shared
                    .try_lock()?
                    .as_ref()
                    .map(|state| self.lookup_in(state, receipt))
                    .transpose()?
            };
            if let Some(current) = &current {
                if current.state != ReceiptState::Accepted {
                    return Ok(current.clone());
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(current.unwrap_or_else(|| unknown(receipt)));
            }
            tokio::select! {
                _ = &mut notified => {},
                _ = tokio::time::sleep(Duration::from_millis(1)), if current.is_none() => {},
                _ = tokio::time::sleep_until(deadline) => {},
            }
        }
    }
}

impl Journal {
    fn lookup_in(&self, state: &State, receipt: &Receipt) -> Result<Receipt> {
        if let Some(current) = self.status_in(state, receipt.operation_id)? {
            if current.store_generation == receipt.store_generation
                && current.writer_epoch == receipt.writer_epoch
                && current.sequence == receipt.sequence
            {
                return Ok(current);
            }
        }
        Ok(unknown(receipt))
    }

    pub fn committed_sequence(&self) -> Result<u64> {
        Ok(self.shared.lock()?.committed_sequence)
    }

    pub fn healthy(&self) -> bool {
        !self
            .storage_failed
            .load(std::sync::atomic::Ordering::Acquire)
            && self
                .shared
                .lock_until(Instant::now() + Duration::from_secs(5))
                .is_ok_and(|state| !state.failed && !state.closing && !state.paused && !state.done)
    }
}

impl Journal {
    pub fn shutdown(&mut self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock_until(deadline)?;
        state.closing = true;
        self.shared.notify();
        while !state.done {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(PersistenceError::ShutdownTimeout);
            }
            let (guard, _) = self
                .shared
                .wake
                .wait_timeout(state, remaining)
                .map_err(|_| PersistenceError::Poisoned)?;
            state = guard;
        }
        let failed = state.failed;
        drop(state);
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| PersistenceError::Poisoned)?;
        }
        if failed
            || self
                .storage_failed
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(PersistenceError::WriterFailed);
        }
        Ok(())
    }

    pub fn writer_failure(&self) -> Result<Option<String>> {
        let last_error = self.shared.lock()?.last_error.clone();
        if last_error.is_none()
            && self
                .storage_failed
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(Some(
                "immutable storage verification or publication failed".into(),
            ));
        }
        Ok(last_error)
    }
}

fn expired(id: OperationId) -> bool {
    matches!(
        id.validate_at(mfn_core::current_timestamp()),
        Err(mfn_core::v2::ContractError::ExpiredOperation)
    )
}

fn unknown(receipt: &Receipt) -> Receipt {
    let mut receipt = receipt.clone();
    receipt.state = if expired(receipt.operation_id) {
        ReceiptState::Expired
    } else {
        ReceiptState::Unknown
    };
    receipt
}
