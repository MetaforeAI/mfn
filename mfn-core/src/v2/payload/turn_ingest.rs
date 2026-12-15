//! `turn.ingest` request (coordinator-only composite mutation; docs/contracts/v2-turn.md).
use super::{
    turn::TurnSession,
    validate::{collection, identifier, metadata, tags},
};
use crate::v2::{ContractError, MemoryId, Result, Retention};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Subject ids, and nothing a caller writes, live in [2^62, 2^64).
pub const SUBJECT_RANGE_START: u64 = 1 << 62;
pub const MAX_INGEST_MEMORIES: usize = 4;
pub const MAX_INGEST_TAGS: usize = 32;
pub const MAX_ASSOCIATION_KEYS: usize = 8;
pub const MAX_SUBJECTS: usize = 12;
pub const MAX_SUBJECT_LABEL_BYTES: usize = 128;
pub const MAX_DELIVERED: usize = 32;
/// Every tag MFN derives starts with this; callers cannot write it.
pub const DERIVED_TAG_PREFIX: &str = "mfn.";
/// A tag is at most this many UTF-8 bytes (`mfn.ns:<key>` included).
const MAX_TAG_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Actor,
    Entity,
}

impl SubjectKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Actor => "actor",
            Self::Entity => "entity",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestSubject {
    pub kind: SubjectKind,
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestMemory {
    pub memory_id: MemoryId,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    #[serde(default)]
    pub retention: Retention,
    #[serde(default)]
    pub association_keys: Vec<String>,
    #[serde(default)]
    pub subjects: Vec<IngestSubject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivered {
    pub memory_id: MemoryId,
    pub anchor: MemoryId,
    #[serde(default)]
    pub used: bool,
    #[serde(default = "full_activation")]
    pub activation: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnIngest {
    pub turn_id: uuid::Uuid,
    pub session: TurnSession,
    pub occurred_at_us: u64,
    #[serde(default)]
    pub predecessor_memory_id: Option<MemoryId>,
    pub memories: Vec<IngestMemory>,
    #[serde(default)]
    pub delivered: Vec<Delivered>,
}

impl TurnIngest {
    /// Every byte, count, range and reserved-range rule of the request schema.
    ///
    /// # Errors
    /// The first violated rule.
    pub fn validate(&self) -> Result<()> {
        identifier(&self.session.id)?;
        if let Some(predecessor) = self.predecessor_memory_id {
            caller_memory_id(predecessor)?;
        }
        if self.memories.is_empty() || self.memories.len() > MAX_INGEST_MEMORIES {
            return Err(ContractError::Config("memories is 1..4 entries"));
        }
        let mut seen = Vec::with_capacity(self.memories.len());
        for memory in &self.memories {
            memory.validate()?;
            if seen.contains(&memory.memory_id) {
                return Err(ContractError::Config("duplicate memory_id in one turn"));
            }
            seen.push(memory.memory_id);
        }
        collection(self.delivered.len(), MAX_DELIVERED)?;
        for delivered in &self.delivered {
            delivered.validate(&seen)?;
        }
        Ok(())
    }
}

impl IngestMemory {
    fn validate(&self) -> Result<()> {
        caller_memory_id(self.memory_id)?;
        if self.content.is_empty() {
            return Err(ContractError::Config("empty memory content"));
        }
        collection(self.tags.len(), MAX_INGEST_TAGS)?;
        tags(&self.tags)?;
        if self
            .tags
            .iter()
            .any(|tag| tag.starts_with(DERIVED_TAG_PREFIX))
        {
            return Err(ContractError::Config("the mfn. tag prefix is reserved"));
        }
        metadata(&self.metadata)?;
        self.retention.validate()?;
        collection(self.association_keys.len(), MAX_ASSOCIATION_KEYS)?;
        for key in &self.association_keys {
            identifier(key)?;
            if namespace_tag(key).len() > MAX_TAG_BYTES {
                return Err(ContractError::Config("mfn.ns:<key> exceeds 128 bytes"));
            }
        }
        collection(self.subjects.len(), MAX_SUBJECTS)?;
        for subject in &self.subjects {
            identifier(&subject.key)?;
            if subject.label.len() > MAX_SUBJECT_LABEL_BYTES {
                return Err(ContractError::Config("subject label exceeds 128 bytes"));
            }
        }
        Ok(())
    }
}

impl Delivered {
    fn validate(&self, turn: &[MemoryId]) -> Result<()> {
        caller_memory_id(self.memory_id)?;
        if !turn.contains(&self.anchor) {
            return Err(ContractError::Config(
                "delivered anchor is not a memory of this turn",
            ));
        }
        if !self.activation.is_finite() || self.activation <= 0.0 || self.activation > 1.0 {
            return Err(ContractError::Config("delivered activation is in (0, 1]"));
        }
        Ok(())
    }
}

/// A caller's memory id: [2^62, 2^64) holds the subject ids.
fn caller_memory_id(id: MemoryId) -> Result<()> {
    if id.get() >= SUBJECT_RANGE_START {
        return Err(ContractError::Config("memory_id must be below 2^62"));
    }
    Ok(())
}

/// The derived namespace tag of an association key.
#[must_use]
pub fn namespace_tag(key: &str) -> String {
    format!("{DERIVED_TAG_PREFIX}ns:{key}")
}

fn full_activation() -> f64 {
    1.0
}
