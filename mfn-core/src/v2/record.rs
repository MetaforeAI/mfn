//! Versioned owning-layer record identity; read durability is never persisted.
use super::{ContractError, MemoryId, OperationId, Receipt, ReceiptState, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// An owning journal sequence, not a timestamp or an access-counter revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContentRevision(MemoryId);

impl ContentRevision {
    pub fn new(sequence: u64) -> Result<Self> {
        Ok(Self(MemoryId::new(sequence)?))
    }

    pub fn get(self) -> u64 {
        self.0.get()
    }
}

/// Immutable identity of the receipt that admitted the originating mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptIdentity {
    pub store_generation: Uuid,
    pub writer_epoch: Uuid,
    pub sequence: u64,
    pub operation_id: OperationId,
}

impl ReceiptIdentity {
    pub fn receipt(self, state: ReceiptState) -> Receipt {
        Receipt {
            store_generation: self.store_generation,
            writer_epoch: self.writer_epoch,
            sequence: self.sequence,
            operation_id: self.operation_id,
            state,
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.receipt(ReceiptState::Unknown).validate()
    }
}

impl From<&Receipt> for ReceiptIdentity {
    fn from(receipt: &Receipt) -> Self {
        Self {
            store_generation: receipt.store_generation,
            writer_epoch: receipt.writer_epoch,
            sequence: receipt.sequence,
            operation_id: receipt.operation_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub layer: u8,
    pub receipt: ReceiptIdentity,
}

impl Provenance {
    pub fn validate(&self, revision: ContentRevision) -> Result<()> {
        self.receipt.validate()?;
        if !(1..=5).contains(&self.layer) || revision.get() != self.receipt.sequence {
            return Err(ContractError::Identifier("record provenance/revision"));
        }
        Ok(())
    }
}
