use super::Action;
use crate::v2::{bounded_json, validate_pool_id, Result, MAX_FRAME_BYTES};
use serde::Serialize;
use serde_json::{json, Value};

impl Action {
    pub fn operation(&self) -> &'static str {
        match self {
            Self::Ping(_) => "ping",
            Self::HealthGet(_) => "health.get",
            Self::StatsGet(_) => "stats.get",
            Self::PoolPut(_) => "pool.put",
            Self::PoolGet(_) => "pool.get",
            Self::PoolList(_) => "pool.list",
            Self::PoolDelete(_) => "pool.delete",
            Self::MemoryPut(_) => "memory.put",
            Self::MemoryDelete(_) => "memory.delete",
            Self::MemoryPeek(_) => "memory.peek",
            Self::OperationGet(_) => "operation.get",
            Self::PauseWrites(_) => "admin.pause_writes",
            Self::ResumeWrites(_) => "admin.resume_writes",
            Self::Flush(_) => "admin.flush",
            Self::Snapshot(_) => "admin.snapshot",
            Self::CheckpointPin(_) => "admin.checkpoint.pin",
            Self::CheckpointRelease(_) => "admin.checkpoint.release",
            Self::TurnRecall(_) => "turn.recall",
            Self::TurnIngest(_) => "turn.ingest",
            Self::EmbeddersReload(_) => "admin.embedders.reload",
            Self::TlsReload(_) => "admin.tls.reload",
            Self::PeersReload(_) => "admin.peers.reload",
            Self::DistributionStatus(_) => "admin.distribution.status",
        }
    }
}

impl Action {
    /// Normalize native defaults and declared numeric types before hashing.
    pub fn normalized_payload(&self, layer: u8) -> Result<Value> {
        match self {
            Self::PoolPut(value) => value_json(&value.resolve(layer)?),
            Self::PoolList(value) => value_json(value),
            Self::MemoryPut(value) => value_json(value),
            Self::MemoryDelete(value) | Self::MemoryPeek(value) => value_json(value),
            Self::OperationGet(value) => value_json(value),
            Self::CheckpointPin(value) | Self::CheckpointRelease(value) => value_json(value),
            Self::TurnRecall(value) => value_json(value),
            Self::TurnIngest(value) => value_json(value),
            _ => Ok(json!({})),
        }
    }
}

/// Layer identity: operation, pool (or null) and normalized payload, only.
pub fn layer_intent(
    operation: &str,
    pool: Option<&str>,
    action: &Action,
    layer: u8,
) -> Result<Value> {
    if operation != action.operation() {
        return Err(crate::v2::ContractError::Config(
            "operation/action mismatch",
        ));
    }
    if let Some(pool) = pool {
        validate_pool_id(pool)?;
    }
    let capability = crate::v2::Operation::lookup(operation)?;
    capability.validate_layer(layer)?;
    if capability.pool != pool.is_some() {
        return Err(crate::v2::ContractError::Config(
            "intent pool scope mismatch",
        ));
    }
    Ok(
        json!({"operation": operation, "pool_id": pool, "payload": action.normalized_payload(layer)?}),
    )
}

fn value_json(value: &impl Serialize) -> Result<Value> {
    // Bound before allocating the tree; preserve f32 -> f64 exact promotion
    // rather than reparsing the shortest textual f32 representation as f64.
    bounded_json(value, MAX_FRAME_BYTES)?;
    serde_json::to_value(value).map_err(|_| crate::v2::ContractError::Serialization)
}
