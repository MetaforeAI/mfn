//! Complete canonical rows: pools, one row per arrival, one pointer per transition
//! under its source. No derived index is checkpointed; restore rebuilds it.
use super::{checkpoint_keys as keys, effect, effect::Effect, CpeStore, Result, StoreError};
use mfn_persistence::{checkpoint::CheckpointTxn, Event, Manifest, PersistenceError};
use std::time::Instant;

pub(super) fn decode(value: &serde_json::Value) -> mfn_persistence::Result<Effect> {
    Effect::decode(value).map_err(|error| match error {
        StoreError::RetiredFormat => PersistenceError::LegacyStorage,
        _ => PersistenceError::Corrupt("CPE canonical effect"),
    })
}

pub(super) fn validate_event(effect: &Effect, event: &Event) -> mfn_persistence::Result<()> {
    let origin = mfn_core::v2::ReceiptIdentity::from(&event.receipt);
    let valid = match effect {
        Effect::Experienced { experience, .. } => experience.receipt == origin,
        Effect::GuardedForget { guard, receipt, .. } => {
            *receipt == origin && guard.store_generation == receipt.store_generation
        }
        Effect::Row { .. } | Effect::Pointer { .. } => false,
        _ => true,
    };
    if !valid {
        return Err(PersistenceError::Corrupt("CPE event origin"));
    }
    Ok(())
}

pub(super) fn put(txn: &mut CheckpointTxn<'_>, effect: &Effect) -> mfn_persistence::Result<()> {
    let key = keys::canonical(effect).ok_or(PersistenceError::Corrupt("CPE canonical key"))?;
    let value = effect
        .encode()
        .map_err(|_| PersistenceError::Corrupt("CPE effect"))?;
    txn.put(
        &key,
        &mfn_core::v2::bounded_json(&value, mfn_core::v2::MAX_FRAME_BYTES)?,
    )
}

pub(super) fn apply(
    txn: &mut CheckpointTxn<'_>,
    event: &Event,
    deadline: Instant,
) -> mfn_persistence::Result<()> {
    if Instant::now() >= deadline {
        return Err(PersistenceError::Deadline);
    }
    let effect = decode(&event.payload)?;
    validate_event(&effect, event)?;
    match &effect {
        Effect::PoolPut { .. } => put(txn, &effect),
        Effect::Experienced {
            pool_id,
            experience,
        } => effect::rows_of(pool_id, experience)
            .iter()
            .try_for_each(|row| put(txn, row)),
        Effect::PoolDelete { pool_id } => {
            txn.delete(&keys::pool(pool_id))?;
            txn.delete_prefix(&keys::pool_prefix(pool_id))
        }
        Effect::Forget { pool_id, memory_id } => {
            super::checkpoint_forget::forget(txn, pool_id, *memory_id, u64::MAX, deadline)
        }
        Effect::GuardedForget {
            pool_id,
            guard,
            receipt,
        } => super::checkpoint_forget::apply(txn, pool_id, guard, *receipt, deadline),
        Effect::Row { .. } | Effect::Pointer { .. } => {
            Err(PersistenceError::Corrupt("canonical row as a WAL effect"))
        }
    }
}

impl CpeStore {
    pub fn checkpoint(&self) -> Result<Manifest> {
        self.checkpoint_until(Instant::now() + std::time::Duration::from_secs(300))
    }
    pub fn checkpoint_until(&self, deadline: Instant) -> Result<Manifest> {
        let result = self
            .journal
            .checkpoint_until(&self.engine_root, deadline, |txn, event| {
                apply(txn, event, deadline)
            });
        self.snapshots.record(&result);
        Ok(result?)
    }
    pub fn checkpoint_due(&self, now: u64) -> Result<bool> {
        Ok(self.journal.checkpoint_due(now)?)
    }
    pub fn pin_checkpoint_until(
        &self,
        id: uuid::Uuid,
        deadline: Instant,
    ) -> Result<mfn_persistence::checkpoint::CheckpointLease> {
        Ok(self.journal.pin_checkpoint_until(id, deadline)?)
    }
    pub fn release_checkpoint_until(&self, id: uuid::Uuid, deadline: Instant) -> Result<()> {
        Ok(self.journal.release_checkpoint_until(id, deadline)?)
    }
}
