use super::validate::{identifier, top_k};
use crate::v2::{OperationId, Result, VectorSpace};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolPut {
    pub vector_space: Option<VectorSpace>,
    pub capacity: usize,
}

impl PoolPut {
    pub fn validate(&self) -> Result<()> {
        if let Some(space) = &self.vector_space {
            space.validate()?;
        }
        if self.capacity == 0 {
            return Err(crate::v2::ContractError::Config("zero pool capacity"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolDescriptor {
    pub vector_space: VectorSpace,
    pub capacity: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool_incarnation: Option<u64>,
}

impl PoolPut {
    pub fn resolve(&self, layer: u8) -> Result<PoolDescriptor> {
        self.validate()?;
        if !(1..=5).contains(&layer) {
            return Err(crate::v2::ContractError::Config("layer outside 1..5"));
        }
        Ok(PoolDescriptor {
            vector_space: self.vector_space.clone().unwrap_or_else(|| VectorSpace {
                id: "caller-patterns".into(),
                dimensions: 256,
                mode: crate::v2::VectorMode::Caller,
            }),
            capacity: self.capacity,
            pool_incarnation: None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub after: Option<String>,
    #[serde(default = "super::validate::default_top_k")]
    pub top_k: usize,
}

impl Page {
    pub fn validate(&self) -> Result<()> {
        top_k(self.top_k)?;
        if let Some(after) = &self.after {
            identifier(after)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationGet {
    pub operation_id: OperationId,
}
