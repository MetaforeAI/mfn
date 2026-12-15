//! Discarding a pool's learned state: at open, with
//! `MFN_DSR_MAPPING_MISMATCH=discard`, for every pool whose stored mapping
//! is held, and online, through `internal.mapping.reset`, for one pool.
//! Both journal `mapping_discard`, whose replay and checkpoint drop the
//! pool's mapping rows and count one more generation of the pool's unit ids
//! (so no id a dropped unit had is given to a later one); nothing else.
use super::request::{open_discard_intent, reset_intent, ResetRequest};
use crate::v2::{effect::Effect, DsrStore, Result, StoreError};
use mfn_core::v2::{validate_pool_id, OperationId, Receipt, ReceiptState, VectorMode};
use mfn_persistence::PersistenceError;
use serde_json::Value;
use std::time::{Duration, Instant};

/// How long an open may wait for its discards to commit.
const OPEN_DISCARD_DEADLINE: Duration = Duration::from_secs(30);

impl DsrStore {
    /// `internal.mapping.reset`. Admission only; await the receipt. A retry
    /// with the same ID returns the original receipt and discards nothing.
    pub fn admit_mapping_reset_until(
        &self,
        pool: &str,
        _request: &ResetRequest,
        id: OperationId,
        deadline: Instant,
    ) -> Result<Receipt> {
        validate_pool_id(pool)?;
        let intent = reset_intent(pool);
        let gate = self
            .mutation
            .try_lock_until(deadline)
            .ok_or(StoreError::Deadline)?;
        if let Some(receipt) = self.journal.retry_until(id, &intent, deadline)? {
            return Ok(receipt);
        }
        {
            let state = self
                .state
                .try_read_until(deadline)
                .ok_or(StoreError::Deadline)?;
            let found = state.pools.get(pool).ok_or(StoreError::PoolNotFound)?;
            if found.descriptor.vector_space.mode != VectorMode::Caller {
                return Err(StoreError::NoVectorSpace);
            }
        }
        let receipt = self.admit_discard(pool, id, &intent, deadline);
        drop(gate);
        receipt
    }
}

impl DsrStore {
    /// Journals one discard of an existing pool and applies it in the
    /// journal's apply step; the caller holds the mutation gate.
    fn admit_discard(
        &self,
        pool: &str,
        id: OperationId,
        intent: &Value,
        deadline: Instant,
    ) -> Result<Receipt> {
        let payload = Effect::MappingDiscard {
            pool_id: pool.to_owned(),
        }
        .encode()?;
        let mut state = self
            .state
            .try_write_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let found = state.pools.get(pool).ok_or(StoreError::PoolNotFound)?;
        // Every discard starts a new generation of unit ids; the last one
        // would leave a later mapping none to name its units with.
        if found.generation == u32::MAX {
            return Err(StoreError::Capacity);
        }
        let mut dropped = None;
        let receipt = self
            .journal
            .admit_until(id, intent, payload, deadline, |_| {
                let (mapping, any) = state.discard_mapping(pool);
                state.discarded += u64::from(any);
                dropped = mapping;
            })?;
        drop(state);
        drop(dropped);
        Ok(receipt)
    }
}

impl DsrStore {
    /// At open with the discard setting: one discard per held pool, each
    /// committed before the next and before the store serves.
    pub(in crate::v2) fn discard_held_at_open(&self) -> Result<()> {
        let deadline = Instant::now() + OPEN_DISCARD_DEADLINE;
        let held = self
            .state
            .try_read_until(deadline)
            .ok_or(StoreError::Deadline)?
            .held();
        for (pool, _) in held {
            let receipt = {
                let _gate = self
                    .mutation
                    .try_lock_until(deadline)
                    .ok_or(StoreError::Deadline)?;
                let intent = open_discard_intent(&pool);
                self.admit_discard(&pool, OperationId::new(), &intent, deadline)?
            };
            self.committed_by(&receipt, deadline)?;
        }
        Ok(())
    }

    /// Waits on the calling thread, at open only, for `receipt` to commit.
    fn committed_by(&self, receipt: &Receipt, deadline: Instant) -> Result<()> {
        loop {
            let found = self.journal.status_until(receipt.operation_id, deadline)?;
            match found.map(|current| current.state) {
                Some(ReceiptState::Committed) => return Ok(()),
                Some(ReceiptState::Accepted) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Some(ReceiptState::Accepted) => return Err(StoreError::Deadline),
                _ => return Err(PersistenceError::WriterFailed.into()),
            }
        }
    }
}
