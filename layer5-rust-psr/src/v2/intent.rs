use super::{Result, StoreError};
use mfn_core::v2::payload::{layer_intent, Action};

pub(super) fn action(pool: &str, action: &Action) -> Result<serde_json::Value> {
    action.validate()?;
    let operation = match action {
        Action::PoolPut(_) => "pool.put",
        Action::PoolDelete(_) => "pool.delete",
        _ => return Err(StoreError::InvalidRecord),
    };
    Ok(layer_intent(operation, Some(pool), action, 5)?)
}

/// An observation's retry identity: pool, timestamp, node count, normalized edges, and extends.
pub(super) fn observe(
    pool: &str,
    request: &super::shape::ObserveRequest,
    graph: &super::shape::Graph,
) -> serde_json::Value {
    serde_json::json!({
        "operation": super::shape::OBSERVE,
        "pool_id": pool,
        "payload": {
            "occurred_at_us": request.occurred_at_us,
            "node_count": graph.node_count(),
            "edges": graph.edges(),
            "extends": request.extends,
        }
    })
}
