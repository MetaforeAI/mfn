use crate::v2::{ContractError, Result};
use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointRef {
    #[serde(deserialize_with = "lease_id")]
    pub lease_id: Uuid,
}

impl CheckpointRef {
    pub fn validate(&self) -> Result<()> {
        if self.lease_id.is_nil() {
            return Err(ContractError::Identifier("nil checkpoint lease"));
        }
        Ok(())
    }
}

fn lease_id<'de, D: Deserializer<'de>>(decoder: D) -> std::result::Result<Uuid, D::Error> {
    use serde::de::Error;
    let text = String::deserialize(decoder)?;
    let id = Uuid::parse_str(&text).map_err(D::Error::custom)?;
    if text != id.to_string() || id.is_nil() {
        return Err(D::Error::custom("canonical non-nil lease UUID required"));
    }
    Ok(id)
}
