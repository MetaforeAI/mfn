//! Canonical DSR checkpoint rows: `[0] + pool` a pool's descriptor (as its
//! `pool_put` effect), `[4] + pool + 0x00 + row key` a mapping row (see
//! `learned::rows`), `[5] + pool` how many times the pool's learned state
//! was discarded. Nothing else: no row names a memory or holds one.
//! `[1]` held records in format 1 and is refused as an older store.
use super::effect::{Effect, Undecodable};
use super::{learned::rows as mapping_rows, state::State, DsrStore, Result};
use mfn_persistence::{
    checkpoint::{CheckpointTxn, Restore},
    Event, Manifest, PersistenceError,
};

/// The refusal of anything an earlier format of layer 2 wrote; the store
/// maps it to [`super::StoreError::OlderFormat`] at open.
pub(super) const OLDER: &str = "DSR store written by an older format";
const POOL: u8 = 0;
/// Format 1 kept every memory record under this prefix.
const RECORDS: u8 = 1;
const GENERATION: u8 = 5;

pub(super) fn restore(state: &mut State, item: Restore<'_>) -> mfn_persistence::Result<()> {
    let effect = match item {
        Restore::Canonical { key, value, .. } => return restore_row(state, key, value),
        Restore::Event(event) => {
            state.finish_checkpoint_mappings().map_err(replay_error)?;
            decode(&event.payload)?
        }
    };
    state.replay(effect).map_err(replay_error)
}

fn restore_row(state: &mut State, key: &[u8], value: &[u8]) -> mfn_persistence::Result<()> {
    match key.first() {
        Some(&mapping_rows::PREFIX) => mapping_rows::restore(state, key, value),
        Some(&GENERATION) => restore_generation(state, key, value),
        Some(&POOL) => {
            let effect = decode(&mfn_core::v2::strict_json(value)?)?;
            if canonical_key(&effect).as_deref() != Some(key) {
                return Err(PersistenceError::Corrupt(
                    "DSR checkpoint key/effect mismatch",
                ));
            }
            state.replay(effect).map_err(replay_error)
        }
        Some(&RECORDS) => Err(PersistenceError::Corrupt(OLDER)),
        _ => Err(PersistenceError::Corrupt("DSR checkpoint key")),
    }
}

fn restore_generation(state: &mut State, key: &[u8], value: &[u8]) -> mfn_persistence::Result<()> {
    let pool = std::str::from_utf8(&key[1..])
        .map_err(|_| PersistenceError::Corrupt("DSR generation key"))?;
    let bytes: [u8; 4] = value
        .try_into()
        .map_err(|_| PersistenceError::Corrupt("DSR generation value"))?;
    let found = state.pools.get_mut(pool);
    let found = found.ok_or(PersistenceError::Corrupt("DSR generation of no pool"))?;
    found.generation = u32::from_be_bytes(bytes);
    Ok(())
}

pub(super) fn replay_error(error: super::StoreError) -> PersistenceError {
    match error {
        super::StoreError::Capacity => PersistenceError::Capacity,
        _ => PersistenceError::Corrupt("DSR canonical replay"),
    }
}

pub(super) fn decode(value: &serde_json::Value) -> mfn_persistence::Result<Effect> {
    Effect::decode(value).map_err(|why| match why {
        Undecodable::Older => PersistenceError::Corrupt(OLDER),
        Undecodable::Corrupt => PersistenceError::Corrupt("DSR canonical effect"),
    })
}

pub(super) fn apply(txn: &mut CheckpointTxn<'_>, event: &Event) -> mfn_persistence::Result<()> {
    let effect = decode(&event.payload)?;
    match &effect {
        Effect::PoolPut { pool_id, .. } => {
            let value = effect
                .encode()
                .map_err(|_| PersistenceError::Corrupt("DSR effect"))?;
            let bytes = mfn_core::v2::bounded_json(&value, mfn_core::v2::MAX_FRAME_BYTES)?;
            txn.put(&pool_key(pool_id), &bytes)
        }
        Effect::PoolDelete { pool_id } => {
            txn.delete(&pool_key(pool_id))?;
            txn.delete(&generation_key(pool_id))?;
            txn.delete_prefix(&mapping_rows::prefix(pool_id))
        }
        Effect::MappingLearn { pool_id, learn } => mapping_rows::checkpoint(txn, pool_id, learn),
        Effect::MappingDiscard { pool_id } => {
            txn.delete_prefix(&mapping_rows::prefix(pool_id))?;
            discarded_once_more(txn, pool_id)
        }
    }
}

/// The pool's discard count, one higher, in the checkpoint candidate.
fn discarded_once_more(txn: &mut CheckpointTxn<'_>, pool: &str) -> mfn_persistence::Result<()> {
    let key = generation_key(pool);
    let current = match txn.get(&key)? {
        None => 0,
        Some(bytes) => {
            let bytes: [u8; 4] = bytes
                .try_into()
                .map_err(|_| PersistenceError::Corrupt("DSR generation value"))?;
            u32::from_be_bytes(bytes)
        }
    };
    let next = current
        .checked_add(1)
        .ok_or(PersistenceError::Corrupt("DSR generation overflow"))?;
    txn.put(&key, &next.to_be_bytes())
}

fn canonical_key(effect: &Effect) -> Option<Vec<u8>> {
    match effect {
        Effect::PoolPut { pool_id, .. } => Some(pool_key(pool_id)),
        _ => None,
    }
}

fn pool_key(pool: &str) -> Vec<u8> {
    let mut key = vec![POOL];
    key.extend_from_slice(pool.as_bytes());
    key
}

fn generation_key(pool: &str) -> Vec<u8> {
    let mut key = vec![GENERATION];
    key.extend_from_slice(pool.as_bytes());
    key
}

impl DsrStore {
    pub fn checkpoint(&self) -> Result<Manifest> {
        self.checkpoint_until(std::time::Instant::now() + std::time::Duration::from_secs(300))
    }

    pub fn checkpoint_until(&self, deadline: std::time::Instant) -> Result<Manifest> {
        let result = self
            .journal
            .checkpoint_until(&self.engine_root, deadline, apply);
        self.snapshots.record(&result);
        Ok(result?)
    }

    pub fn checkpoint_due(&self, now: u64) -> Result<bool> {
        Ok(self.journal.checkpoint_due(now)?)
    }

    pub fn pin_checkpoint(
        &self,
        lease_id: uuid::Uuid,
    ) -> Result<mfn_persistence::checkpoint::CheckpointLease> {
        Ok(self.journal.pin_checkpoint(lease_id)?)
    }

    pub fn release_checkpoint(&self, lease_id: uuid::Uuid) -> Result<()> {
        Ok(self.journal.release_checkpoint(lease_id)?)
    }
}

impl DsrStore {
    pub fn pin_checkpoint_until(
        &self,
        lease_id: uuid::Uuid,
        deadline: std::time::Instant,
    ) -> Result<mfn_persistence::checkpoint::CheckpointLease> {
        Ok(self.journal.pin_checkpoint_until(lease_id, deadline)?)
    }

    pub fn release_checkpoint_until(
        &self,
        lease_id: uuid::Uuid,
        deadline: std::time::Instant,
    ) -> Result<()> {
        Ok(self.journal.release_checkpoint_until(lease_id, deadline)?)
    }
}
