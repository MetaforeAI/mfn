//! Coordinator-facing conditional lifecycle and audited resolution contracts.
use super::{ContentRevision, ContractError, MemoryId, OperationId, Provenance, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpiryCandidate {
    pub pool_id: String,
    pub memory_id: MemoryId,
    pub content_revision: ContentRevision,
    pub provenance: Provenance,
    pub expires_at_us: u64,
}

impl ExpiryCandidate {
    pub fn validate(&self) -> Result<()> {
        super::validate_pool_id(&self.pool_id)?;
        self.provenance.validate(self.content_revision)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionAction {
    RetryOriginal,
    StopRetrying,
}

/// `actor` is supplied by authentication, never trusted from this request.
/// Stopping a delete retains its tombstone; this cannot imply rollback/erasure.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatorResolution {
    pub resolution_id: OperationId,
    pub operation_id: OperationId,
    pub expected_workflow_revision: ContentRevision,
    pub action: ResolutionAction,
    pub reason: String,
}

impl OperatorResolution {
    pub fn validate_at(&self, now_us: u64) -> Result<()> {
        self.resolution_id.validate_at(now_us)?;
        self.operation_id.issued_at_us()?;
        if self.reason.trim().is_empty() || self.reason.len() > 1024 {
            return Err(ContractError::Config(
                "resolution reason must contain 1..1024 bytes",
            ));
        }
        if self.resolution_id == self.operation_id {
            return Err(ContractError::Identifier(
                "distinct resolution identity required",
            ));
        }
        if self.action == ResolutionAction::RetryOriginal {
            self.operation_id.validate_at(now_us)?;
        }
        Ok(())
    }
}
