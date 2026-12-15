use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::OperationId;

/// Stable default: asynchronously wait for the background group commit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Durability {
    Accepted,
    #[default]
    Committed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptState {
    Accepted,
    Committed,
    Failed,
    Unknown,
    Expired,
}

/// Epoch and operation ID prevent sequence reuse from creating false commitment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub store_generation: Uuid,
    pub writer_epoch: Uuid,
    pub sequence: u64,
    pub operation_id: OperationId,
    pub state: ReceiptState,
}

impl Receipt {
    pub fn validate(&self) -> super::Result<()> {
        if self.store_generation.is_nil() || self.writer_epoch.is_nil() || self.sequence == 0 {
            return Err(super::ContractError::Identifier("receipt identity"));
        }
        self.operation_id.issued_at_us()?;
        Ok(())
    }
}
