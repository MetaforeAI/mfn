use super::{Result, StoreError};
use mfn_core::v2::payload::{layer_intent, Action};
use serde_json::Value;

pub(super) fn action(pool_id: &str, action: &Action) -> Result<Value> {
    let operation = match action {
        Action::PoolPut(_) => "pool.put",
        Action::PoolDelete(_) => "pool.delete",
        _ => return Err(StoreError::InvalidRecord),
    };
    Ok(layer_intent(operation, Some(pool_id), action, 2)?)
}
