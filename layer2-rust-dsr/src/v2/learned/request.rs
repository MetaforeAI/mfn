//! The payloads of `internal.mapping.learn`, `internal.mapping.activate`,
//! `internal.mapping.reset` and `internal.mapping.warm` and their checks.
//! A learn carries 1..=8 events, applied in order in one journal admission;
//! its intent and effect carry the SHA-256 of the whole request, never its embeddings.
use super::super::{Result, StoreError};
use mfn_core::v2::VectorSpace;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Most context items, and most used patterns, in one event or activation.
pub(in crate::v2) const MAX_ITEMS: usize = 64;
/// Most events in one learn.
pub(in crate::v2) const MAX_EVENTS: usize = 8;
/// Most embeddings in one `internal.mapping.warm` call.
pub(in crate::v2) const MAX_WARM: usize = 256;

/// What one experience taught: its events, applied in order.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnRequest {
    pub events: Vec<LearnEvent>,
}

/// What fired together, as embeddings of the pool's space.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearnEvent {
    pub input: Vec<f32>,
    /// Most recent last; may be empty.
    #[serde(default)]
    pub context: Vec<Vec<f32>>,
    /// What was delivered and used; may be empty.
    #[serde(default)]
    pub used: Vec<Vec<f32>>,
}

/// An input and its context, as embeddings of the pool's space.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivateRequest {
    pub input: Vec<f32>,
    /// Most recent last; may be empty.
    #[serde(default)]
    pub context: Vec<Vec<f32>>,
}

/// The payload of `internal.mapping.reset`: nothing.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetRequest {}

/// Externally held embeddings replayed into in-RAM provisional buffers.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WarmRequest {
    pub embeddings: Vec<Vec<f32>>,
}

/// Every embedding must be a finite, non-zero vector of the pool's space.
fn check(space: &VectorSpace, embeddings: &[&Vec<f32>], groups: &[usize]) -> Result<()> {
    if groups.iter().any(|&count| count > MAX_ITEMS) {
        return Err(StoreError::InvalidRecord);
    }
    for embedding in embeddings {
        space.validate_vector(&space.id, embedding)?;
    }
    Ok(())
}

/// The embeddings as slices, in order.
pub(in crate::v2) fn slices(items: &[Vec<f32>]) -> Vec<&[f32]> {
    items.iter().map(Vec::as_slice).collect()
}

impl LearnRequest {
    /// 1..=`MAX_EVENTS` events, each valid in the pool's space.
    pub(in crate::v2) fn validate(&self, space: &VectorSpace) -> Result<()> {
        if self.events.is_empty() || self.events.len() > MAX_EVENTS {
            return Err(StoreError::InvalidRecord);
        }
        self.events
            .iter()
            .try_for_each(|event| event.validate(space))
    }

    /// Hex SHA-256 of a fixed label, the pool id, the event count and every
    /// event's values' bits in request order, each list preceded by its length.
    pub(in crate::v2) fn sha256(&self, pool: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(b"MFN-L2-MAPPING-LEARN-2\0");
        hash.update((pool.len() as u64).to_be_bytes());
        hash.update(pool.as_bytes());
        hash.update((self.events.len() as u64).to_be_bytes());
        for event in &self.events {
            event.hash_into(&mut hash);
        }
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

impl LearnEvent {
    fn validate(&self, space: &VectorSpace) -> Result<()> {
        let all: Vec<&Vec<f32>> = std::iter::once(&self.input)
            .chain(&self.context)
            .chain(&self.used)
            .collect();
        check(space, &all, &[self.context.len(), self.used.len()])
    }

    fn hash_into(&self, hash: &mut Sha256) {
        let groups = [std::slice::from_ref(&self.input), &self.context, &self.used];
        for group in groups {
            hash.update((group.len() as u64).to_be_bytes());
            for embedding in group {
                hash.update((embedding.len() as u64).to_be_bytes());
                embedding
                    .iter()
                    .for_each(|value| hash.update(value.to_bits().to_le_bytes()));
            }
        }
    }
}

impl ActivateRequest {
    pub(in crate::v2) fn validate(&self, space: &VectorSpace) -> Result<()> {
        let all: Vec<&Vec<f32>> = std::iter::once(&self.input).chain(&self.context).collect();
        check(space, &all, &[self.context.len()])
    }
}

impl WarmRequest {
    pub(in crate::v2) fn validate(&self, space: &VectorSpace) -> Result<()> {
        if self.embeddings.len() > MAX_WARM {
            return Err(StoreError::InvalidRecord);
        }
        for embedding in &self.embeddings {
            space.validate_vector(&space.id, embedding)?;
        }
        Ok(())
    }
}

/// The intent of a reset: its operation and pool.
pub(in crate::v2) fn reset_intent(pool: &str) -> serde_json::Value {
    serde_json::json!({"operation": "internal.mapping.reset", "pool_id": pool})
}

/// The intent of a discard at open: no client operation, one per pool.
pub(in crate::v2) fn open_discard_intent(pool: &str) -> serde_json::Value {
    serde_json::json!({"operation": "internal.mapping.discard_at_open", "pool_id": pool})
}

/// The intent of a learn: its operation, pool and request digest.
pub(in crate::v2) fn intent(pool: &str, request_sha256: &str) -> serde_json::Value {
    serde_json::json!({
        "operation": "internal.mapping.learn",
        "pool_id": pool,
        "request_sha256": request_sha256,
    })
}
