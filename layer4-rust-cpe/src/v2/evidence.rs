//! Private owner evidence proof; never compares another owner's sequence.
use super::{graph::RowKey, reads::check_clock, state::Pool, Result, StoreError};
use mfn_core::v2::{MemoryId, ReceiptIdentity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Instant;
use uuid::Uuid;

const SCRATCH_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceGuard {
    pub format_version: u8,
    pub kind: String,
    pub store_generation: Uuid,
    pub memory_id: MemoryId,
    pub evidence_count: u64,
    pub evidence_sha256: [u8; 32],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgetEvidence {
    pub memory_id: MemoryId,
    pub guard: EvidenceGuard,
}

impl EvidenceGuard {
    pub fn validate(&self) -> Result<()> {
        if self.format_version != 1
            || self.kind != "context_evidence"
            || self.store_generation.is_nil()
        {
            return Err(StoreError::InvalidRecord);
        }
        Ok(())
    }
}

impl ForgetEvidence {
    pub(super) fn validate(&self) -> Result<()> {
        self.guard.validate()?;
        if self.memory_id != self.guard.memory_id {
            return Err(StoreError::InvalidRecord);
        }
        Ok(())
    }
}

pub(super) struct Hasher {
    digest: Sha256,
    count: u64,
    generation: Uuid,
    memory_id: MemoryId,
    previous: u64,
}

impl Hasher {
    pub fn new(generation: Uuid, pool: &str, memory_id: MemoryId) -> Self {
        let mut digest = Sha256::new();
        digest.update(b"MFN-CPE-EVIDENCE-1\0");
        digest.update(generation.as_bytes());
        digest.update((pool.len() as u32).to_be_bytes());
        digest.update(pool.as_bytes());
        digest.update(memory_id.get().to_be_bytes());
        Self {
            digest,
            count: 0,
            generation,
            memory_id,
            previous: 0,
        }
    }

    pub fn receipt(&mut self, origin: ReceiptIdentity) -> Result<()> {
        origin.validate()?;
        if origin.store_generation != self.generation || origin.sequence <= self.previous {
            return Err(StoreError::InvalidRecord);
        }
        self.digest.update(origin.store_generation.as_bytes());
        self.digest.update(origin.writer_epoch.as_bytes());
        self.digest.update(origin.sequence.to_be_bytes());
        self.digest.update(origin.operation_id.as_uuid().as_bytes());
        self.previous = origin.sequence;
        self.count += 1;
        Ok(())
    }
}

impl Hasher {
    pub fn finish(mut self) -> EvidenceGuard {
        self.digest.update(self.count.to_be_bytes());
        EvidenceGuard {
            format_version: 1,
            kind: "context_evidence".into(),
            store_generation: self.generation,
            memory_id: self.memory_id,
            evidence_count: self.count,
            evidence_sha256: self.digest.finalize().into(),
        }
    }
}

/// The evidence of `id`: every experience before the sequence `before` that named it,
/// as an arrived memory or as the memory an arrived one follows; one receipt each,
/// in ascending sequence.
pub(super) fn inspect(
    pool: &Pool,
    name: &str,
    generation: Uuid,
    id: MemoryId,
    before: u64,
    deadline: Instant,
) -> Result<EvidenceGuard> {
    let rows = places(pool, id, before, deadline)?;
    let mut hasher = Hasher::new(generation, name, id);
    for (index, key) in rows.into_iter().enumerate() {
        check_clock(index, deadline)?;
        let row = pool.graph.row(key).ok_or(StoreError::InvalidRecord)?;
        hasher.receipt(row.receipt)?;
    }
    if Instant::now() >= deadline {
        return Err(StoreError::Deadline);
    }
    Ok(hasher.finish())
}

/// One row per distinct sequence naming `id`, ascending.
fn places(pool: &Pool, id: MemoryId, before: u64, deadline: Instant) -> Result<Vec<RowKey>> {
    let mut rows = Vec::new();
    let named = pool.graph.rows_of(id).chain(pool.graph.followers_of(id));
    for (index, key) in named.enumerate() {
        check_clock(index, deadline)?;
        if key.0 >= before {
            continue;
        }
        reserve(&mut rows)?;
        rows.push(key);
    }
    rows.sort_unstable();
    rows.dedup_by_key(|key| key.0);
    if Instant::now() >= deadline {
        return Err(StoreError::Deadline);
    }
    Ok(rows)
}

fn reserve(sequences: &mut Vec<RowKey>) -> Result<()> {
    if sequences.len() < sequences.capacity() {
        return Ok(());
    }
    let next = sequences
        .capacity()
        .max(4)
        .checked_mul(2)
        .ok_or(StoreError::Capacity)?;
    let bytes = sequences
        .capacity()
        .checked_add(next)
        .and_then(|n| n.checked_mul(std::mem::size_of::<RowKey>()));
    if bytes.is_none_or(|n| n > SCRATCH_BYTES) {
        return Err(StoreError::Capacity);
    }
    sequences
        .try_reserve_exact(next - sequences.len())
        .map_err(|_| StoreError::Capacity)
}
