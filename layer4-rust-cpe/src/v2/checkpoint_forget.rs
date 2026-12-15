//! Forgetting a memory in a private checkpoint candidate: its rows and pointers go
//! (one prefix), the pointers to its rows from the memories they follow go, and the
//! rows that follow it lose that transition. A guarded forget first hashes the cold
//! evidence before its own receipt, which is the evidence at its own journal
//! position: equal to the guard, that evidence goes; otherwise nothing changes, as
//! when the same event is replayed into memory (`State::prepare`).
use super::{checkpoint, checkpoint_keys as keys, effect::Effect, evidence::Hasher, EvidenceGuard};
use mfn_core::v2::{MemoryId, ReceiptIdentity};
use mfn_persistence::{checkpoint::CheckpointTxn, PersistenceError};
use std::time::Instant;

/// Keys one forget may collect before it refuses: a memory named by more rows than
/// this is past any pool this layer is configured for.
const MAX_COLLECTED: usize = 1 << 20;

#[derive(Default)]
struct Cold {
    pointers: Vec<Vec<u8>>,
    followers: Vec<Vec<u8>>,
}

pub(super) fn forget(
    txn: &mut CheckpointTxn<'_>,
    pool: &str,
    memory: MemoryId,
    before: u64,
    deadline: Instant,
) -> mfn_persistence::Result<()> {
    let cold = collect(txn, pool, memory, before, deadline, None)?;
    remove(txn, pool, memory, before, cold)
}

/// A guarded forget at its own position in the journal the checkpoint is built from.
pub(super) fn apply(
    txn: &mut CheckpointTxn<'_>,
    pool: &str,
    guard: &EvidenceGuard,
    receipt: ReceiptIdentity,
    deadline: Instant,
) -> mfn_persistence::Result<()> {
    let memory = guard.memory_id;
    let mut hasher = Hasher::new(guard.store_generation, pool, memory);
    let cold = collect(
        txn,
        pool,
        memory,
        receipt.sequence,
        deadline,
        Some(&mut hasher),
    )?;
    if &hasher.finish() != guard {
        return Ok(());
    }
    remove(txn, pool, memory, receipt.sequence, cold)
}

fn collect(
    txn: &CheckpointTxn<'_>,
    pool: &str,
    memory: MemoryId,
    before: u64,
    deadline: Instant,
    mut hasher: Option<&mut Hasher>,
) -> mfn_persistence::Result<Cold> {
    let mut cold = Cold::default();
    let mut previous = 0;
    txn.visit_prefix(
        &keys::memory(pool, memory.get()),
        |key: &[u8], bytes: &[u8]| {
            if Instant::now() >= deadline {
                return Err(PersistenceError::Deadline);
            }
            let effect = checkpoint::decode(&mfn_core::v2::strict_json(bytes)?)?;
            let receipt = entry(&effect, key, pool, memory)?;
            if receipt.sequence >= before {
                return Ok(());
            }
            if let Some(hasher) = hasher
                .as_deref_mut()
                .filter(|_| receipt.sequence != previous)
            {
                hasher
                    .receipt(receipt)
                    .map_err(|_| PersistenceError::Corrupt("CPE evidence receipt"))?;
            }
            previous = receipt.sequence;
            cold.note(pool, &effect)
        },
    )?;
    Ok(cold)
}

/// The receipt of one entry under `memory`, after checking it belongs there.
fn entry(
    effect: &Effect,
    key: &[u8],
    pool: &str,
    memory: MemoryId,
) -> mfn_persistence::Result<ReceiptIdentity> {
    let (pool_id, named, receipt) = match effect {
        Effect::Row { pool_id, row } => (pool_id, row.memory_id, row.receipt),
        Effect::Pointer {
            pool_id,
            source,
            receipt,
            ..
        } => (pool_id, *source, *receipt),
        _ => return Err(PersistenceError::Corrupt("CPE memory row type")),
    };
    if pool_id != pool || named != memory || keys::canonical(effect).as_deref() != Some(key) {
        return Err(PersistenceError::Corrupt("CPE memory row identity/order"));
    }
    Ok(receipt)
}

impl Cold {
    fn note(&mut self, pool: &str, effect: &Effect) -> mfn_persistence::Result<()> {
        if self.pointers.len() + self.followers.len() >= MAX_COLLECTED {
            return Err(PersistenceError::Capacity);
        }
        match effect {
            Effect::Row { row, .. } => {
                if let Some(follow) = row.follows {
                    let sequence = row.receipt.sequence;
                    let source = follow.memory_id.get();
                    let key = keys::pointer(pool, source, sequence, row.position);
                    self.pointers.push(key);
                }
            }
            Effect::Pointer {
                target,
                position,
                receipt,
                ..
            } => {
                let key = keys::row(pool, target.get(), receipt.sequence, *position);
                self.followers.push(key);
            }
            _ => return Err(PersistenceError::Corrupt("CPE memory row type")),
        }
        Ok(())
    }
}

fn remove(
    txn: &mut CheckpointTxn<'_>,
    pool: &str,
    memory: MemoryId,
    before: u64,
    cold: Cold,
) -> mfn_persistence::Result<()> {
    let prefix = keys::memory(pool, memory.get());
    if before == u64::MAX {
        txn.delete_prefix(&prefix)?;
    } else {
        txn.delete_prefix_before(&prefix, &keys::memory_at(pool, memory.get(), before))?;
    }
    for key in cold.pointers {
        txn.delete(&key)?;
    }
    for key in cold.followers {
        unfollow(txn, &key)?;
    }
    Ok(())
}

/// Rewrites the row at `key` without the transition into it.
fn unfollow(txn: &mut CheckpointTxn<'_>, key: &[u8]) -> mfn_persistence::Result<()> {
    let Some(bytes) = txn.get(key)? else {
        return Ok(());
    };
    let mut effect = checkpoint::decode(&mfn_core::v2::strict_json(bytes)?)?;
    let Effect::Row { row, .. } = &mut effect else {
        return Err(PersistenceError::Corrupt("CPE follower row type"));
    };
    row.follows = None;
    checkpoint::put(txn, &effect)
}
