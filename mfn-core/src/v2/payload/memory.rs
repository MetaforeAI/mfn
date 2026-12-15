use super::validate;
use crate::v2::{ContractError, MemoryId, Result, Retention, VectorMode, VectorSpace};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Embedding {
    pub space_id: String,
    pub values: Vec<f32>,
}

impl Embedding {
    pub fn validate(&self) -> Result<()> {
        let space = VectorSpace {
            id: self.space_id.clone(),
            dimensions: self.values.len(),
            mode: VectorMode::Caller,
        };
        space.validate_vector(&self.space_id, &self.values)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryPut {
    pub memory_id: MemoryId,
    pub content: String,
    pub embedding: Option<Embedding>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    #[serde(default)]
    pub retention: Retention,
}

impl MemoryPut {
    pub fn validate(&self) -> Result<()> {
        if self.content.is_empty() {
            return Err(ContractError::Config("empty memory content"));
        }
        self.retention.validate()?;
        validate::tags(&self.tags)?;
        validate::metadata(&self.metadata)?;
        if let Some(embedding) = &self.embedding {
            embedding.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRef {
    pub memory_id: MemoryId,
}
