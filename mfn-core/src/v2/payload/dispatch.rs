use super::Action;
use crate::v2::{ContractError, Result};
use serde::de::DeserializeOwned;
use serde_json::Value;

impl Action {
    pub fn decode_for(operation: &str, value: &Value, layer: u8) -> Result<Self> {
        crate::v2::Operation::lookup(operation)?.validate_layer(layer)?;
        let action = Self::decode(operation, value)?;
        if let Self::PoolPut(pool) = &action {
            pool.resolve(layer)?;
        }
        Ok(action)
    }
}

impl Action {
    pub fn decode(operation: &str, value: &Value) -> Result<Self> {
        let action = match operation {
            "ping" => Self::Ping(parse(value)?),
            "health.get" => Self::HealthGet(parse(value)?),
            "stats.get" => Self::StatsGet(parse(value)?),
            "pool.put" => Self::PoolPut(parse(value)?),
            "pool.get" => Self::PoolGet(parse(value)?),
            "pool.list" => Self::PoolList(parse(value)?),
            "pool.delete" => Self::PoolDelete(parse(value)?),
            "memory.put" => Self::MemoryPut(parse(value)?),
            "memory.delete" => Self::MemoryDelete(parse(value)?),
            "memory.peek" => Self::MemoryPeek(parse(value)?),
            "operation.get" => Self::OperationGet(parse(value)?),
            "admin.pause_writes" => Self::PauseWrites(parse(value)?),
            "admin.resume_writes" => Self::ResumeWrites(parse(value)?),
            "admin.flush" => Self::Flush(parse(value)?),
            "admin.snapshot" => Self::Snapshot(parse(value)?),
            "admin.checkpoint.pin" => Self::CheckpointPin(parse(value)?),
            "admin.checkpoint.release" => Self::CheckpointRelease(parse(value)?),
            "turn.recall" => Self::TurnRecall(parse(value)?),
            "turn.ingest" => Self::TurnIngest(parse(value)?),
            "admin.embedders.reload" => Self::EmbeddersReload(parse(value)?),
            "admin.tls.reload" => Self::TlsReload(parse(value)?),
            "admin.peers.reload" => Self::PeersReload(parse(value)?),
            "admin.distribution.status" => Self::DistributionStatus(parse(value)?),
            _ => return Err(ContractError::UnknownOperation),
        };
        action.validate()?;
        Ok(action)
    }
}

impl Action {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::PoolPut(value) => value.validate(),
            Self::CheckpointPin(value) | Self::CheckpointRelease(value) => value.validate(),
            Self::PoolList(value) => value.validate(),
            Self::MemoryPut(value) => value.validate(),
            Self::OperationGet(value) => value.operation_id.issued_at_us().map(|_| ()),
            Self::TurnRecall(value) => value.validate(),
            Self::TurnIngest(value) => value.validate(),
            _ => Ok(()),
        }
    }
}

fn parse<T: DeserializeOwned>(value: &Value) -> Result<T> {
    serde_json::from_value(value.clone()).map_err(|_| ContractError::InvalidJson)
}
