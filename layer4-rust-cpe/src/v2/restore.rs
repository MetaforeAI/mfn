//! Recovery: checkpoint rows first (in key order: pools, then rows and pointers), then
//! the WAL tail after the checkpoint boundary, each event exactly once. The mapping is
//! rebuilt from the rows; pointers are checked and otherwise only serve checkpoints.
use super::{
    checkpoint, checkpoint_keys, effect::Effect, effect::RowRecord, state::State, Result,
    StoreError,
};
use mfn_persistence::{checkpoint::Restore, CommitBoundary, PersistenceError};
use std::time::{Duration, Instant};

pub(super) fn restore(state: &mut State, item: Restore<'_>) -> mfn_persistence::Result<()> {
    let result = match item {
        Restore::Event(event) => {
            let effect = checkpoint::decode(&event.payload)?;
            checkpoint::validate_event(&effect, event)?;
            state
                .prepare(effect, Instant::now() + Duration::from_secs(300))
                .map(|change| drop(state.apply(change)))
        }
        Restore::Canonical {
            boundary,
            key,
            value,
        } => {
            let value = mfn_core::v2::strict_json(value)?;
            let effect = checkpoint::decode(&value)?;
            validate_boundary(&effect, boundary)?;
            if checkpoint_keys::canonical(&effect).as_deref() != Some(key) {
                return Err(PersistenceError::Corrupt(
                    "CPE checkpoint key/effect mismatch",
                ));
            }
            restore_canonical(state, effect)
        }
    };
    result.map_err(|error| match error {
        StoreError::Capacity => PersistenceError::Capacity,
        _ => PersistenceError::Corrupt("CPE canonical replay"),
    })
}

fn validate_boundary(effect: &Effect, boundary: CommitBoundary) -> mfn_persistence::Result<()> {
    let origin = match effect {
        Effect::Row { row, .. } => Some(row.receipt),
        Effect::Pointer { receipt, .. } => Some(*receipt),
        _ => None,
    };
    if origin.is_some_and(|origin| {
        origin.store_generation != boundary.store_generation || origin.sequence > boundary.sequence
    }) {
        return Err(PersistenceError::Corrupt("CPE checkpoint origin"));
    }
    Ok(())
}

fn restore_canonical(state: &mut State, effect: Effect) -> Result<()> {
    match effect {
        Effect::PoolPut { .. } => {
            let change = state.prepare(effect, Instant::now() + Duration::from_secs(300))?;
            drop(state.apply(change));
            Ok(())
        }
        Effect::Row { pool_id, row } => restore_row(state, &pool_id, &row),
        Effect::Pointer { pool_id, .. } => state
            .pools
            .contains_key(&pool_id)
            .then_some(())
            .ok_or(StoreError::PoolNotFound),
        _ => Err(StoreError::InvalidRecord),
    }
}

fn restore_row(state: &mut State, name: &str, record: &RowRecord) -> Result<()> {
    let pool = state.pools.get(name).ok_or(StoreError::PoolNotFound)?;
    let row = record.row();
    if pool.graph.row(record.key()).is_some() {
        return Err(StoreError::InvalidRecord);
    }
    let pool = state.pools.get_mut(name).expect("validated pool");
    let before = pool.bytes();
    pool.graph.insert(record.key(), row);
    state.bytes = state.bytes - before + pool.bytes();
    // Rows arrive in key order, not admission order, and only ever add: the held
    // total grows to the total at the checkpoint, which admission kept in budget.
    state.ensure(state.bytes)?;
    let pool = &state.pools[name];
    if pool.graph.known() > pool.descriptor.capacity {
        return Err(StoreError::Capacity);
    }
    Ok(())
}
