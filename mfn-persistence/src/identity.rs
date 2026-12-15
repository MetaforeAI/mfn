//! Canonical origins use prepared, checked identities, never guessed receipts.
use crate::{Journal, PersistenceError, Result};
use mfn_core::v2::{OperationId, Receipt, ReceiptIdentity, ReceiptState};
use std::{sync::atomic::Ordering, time::Instant};

impl Journal {
    /// A hint, NOT admission. `admit_prepared_until` checks it under reservation.
    /// The layer must retain its own mutation gate across prepare and admission.
    pub fn next_identity_until(
        &self,
        id: OperationId,
        deadline: Instant,
    ) -> Result<ReceiptIdentity> {
        let state = self.shared.lock_until(deadline)?;
        Ok(ReceiptIdentity {
            store_generation: self.generation,
            writer_epoch: self.epoch,
            sequence: state.next_sequence,
            operation_id: id,
        })
    }

    /// Only for provenance validated by canonical replay/admission. This is NOT
    /// arbitrary receipt lookup: a watermark cannot authenticate caller claims.
    /// Unlike the retry ledger, canonical durability does not expire at 7 days.
    pub fn canonical_state(&self, origin: ReceiptIdentity) -> ReceiptState {
        if origin.store_generation != self.generation {
            return ReceiptState::Unknown;
        }
        if origin.sequence <= self.shared.committed.load(Ordering::Acquire) {
            return ReceiptState::Committed;
        }
        if origin.writer_epoch != self.epoch {
            return ReceiptState::Unknown;
        }
        if self.shared.failed.load(Ordering::Acquire) || self.storage_failed.load(Ordering::Acquire)
        {
            return ReceiptState::Failed;
        }
        ReceiptState::Accepted
    }
}

pub(crate) fn check_prepared(expected: Option<ReceiptIdentity>, actual: &Receipt) -> Result<()> {
    if expected.is_some_and(|identity| identity != ReceiptIdentity::from(actual)) {
        return Err(PersistenceError::Conflict);
    }
    Ok(())
}
