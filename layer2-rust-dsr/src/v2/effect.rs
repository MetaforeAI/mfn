use mfn_core::v2::payload::PoolDescriptor;
use serde::{Deserialize, Serialize};

/// The stored format of every journalled effect and checkpointed pool.
/// Format 2 holds pools and learned mappings only; format 1 (a store that
/// also held records) is refused, never read.
pub(super) const FORMAT: u64 = 2;

/// Full canonical effects. Nothing here names a memory or holds one.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Effect {
    PoolPut {
        pool_id: String,
        descriptor: PoolDescriptor,
    },
    PoolDelete {
        pool_id: String,
    },
    /// One learn of the pool's mapping: absolute rows, no embeddings.
    MappingLearn {
        pool_id: String,
        learn: super::learned::MappingEffect,
    },
    /// The pool's learned state discarded: its mapping rows go, nothing else.
    MappingDiscard {
        pool_id: String,
    },
}

/// Why stored bytes are not an effect of this format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Undecodable {
    /// Written by an earlier format of layer 2.
    Older,
    /// Not a well-formed effect of this format.
    Corrupt,
}

impl Effect {
    pub fn encode(&self) -> super::Result<serde_json::Value> {
        let mut value = serde_json::to_value(self)?;
        value["format_version"] = serde_json::json!(FORMAT);
        Ok(value)
    }

    pub fn decode(value: &serde_json::Value) -> Result<Self, Undecodable> {
        match value["format_version"].as_u64() {
            Some(FORMAT) => {}
            Some(version) if version < FORMAT => return Err(Undecodable::Older),
            _ => return Err(Undecodable::Corrupt),
        }
        let mut canonical = value.clone();
        canonical
            .as_object_mut()
            .ok_or(Undecodable::Corrupt)?
            .remove("format_version");
        serde_json::from_value(canonical).map_err(|_| Undecodable::Corrupt)
    }
}
