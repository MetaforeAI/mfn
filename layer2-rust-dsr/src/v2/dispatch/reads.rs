use super::{response, DsrStore, StoreError};
use mfn_core::v2::{operations, payload::Action};
use serde_json::{json, Value};
use std::time::Instant;

pub(super) fn execute(
    store: &DsrStore,
    pool: Option<&str>,
    action: Action,
    deadline: Instant,
) -> anyhow::Result<Value> {
    if Instant::now() >= deadline {
        return Err(StoreError::Deadline.into());
    }
    let result = read(store, pool, action, deadline)?;
    if Instant::now() >= deadline {
        return Err(StoreError::Deadline.into());
    }
    Ok(result)
}

fn read(
    store: &DsrStore,
    pool: Option<&str>,
    action: Action,
    deadline: Instant,
) -> anyhow::Result<Value> {
    match action {
        Action::Ping(_) => Ok(json!({"layer": 2, "protocol_version": 2})),
        Action::HealthGet(_) => health(store, deadline),
        Action::StatsGet(_) => stats(store, deadline),
        Action::PoolGet(_) => response::value(
            &store
                .pool_until(required(pool)?, deadline)?
                .ok_or(StoreError::PoolNotFound)?,
        ),
        Action::PoolList(page) => {
            let (pools, next_cursor) = store.pools_until(&page, deadline)?;
            Ok(json!({"pools": pools, "next_cursor": next_cursor}))
        }
        _ => Err(StoreError::InvalidRecord.into()),
    }
}

pub(super) fn required(pool: Option<&str>) -> anyhow::Result<&str> {
    pool.ok_or_else(|| anyhow::anyhow!("missing validated pool"))
}

fn health(store: &DsrStore, deadline: Instant) -> anyhow::Result<Value> {
    let journal = store.journal.metrics_until(deadline)?;
    let internal = super::mapping::OPERATIONS;
    let capabilities: Vec<_> = operations()
        .iter()
        .filter(|(_, operation)| operation.layers.contains(&2))
        .map(|(name, _)| name)
        .collect();
    let writer = !journal.writer_failed && !journal.admission_closed && !journal.writer_stopped;
    let snapshots = store.snapshot_metrics().healthy;
    let runtime = store.connection_metrics().internal_failures == 0;
    let blockers: Vec<_> = [
        (writer, "writer_unhealthy"),
        (!journal.admission_paused, "admission_paused"),
        (snapshots, "snapshot_unhealthy"),
        (runtime, "runtime_unhealthy"),
    ]
    .into_iter()
    .filter_map(|(healthy, reason)| (!healthy).then_some(reason))
    .collect();
    Ok(json!({
        "layer": 2, "protocol_version": 2, "writer_healthy": writer,
        "admission_paused": journal.admission_paused,
        "ready":blockers.is_empty(), "recovery_complete":true, "runtime_healthy":runtime, "capabilities": capabilities,
        "internal_capabilities": internal,
        "snapshot_healthy": snapshots,
        "internal_connection_failures": store.connection_metrics().internal_failures,
        "readiness_blockers": blockers
    }))
}

fn stats(store: &DsrStore, deadline: Instant) -> anyhow::Result<Value> {
    let mut value = response::value(&store.stats_until(deadline)?)?;
    value["mapping"] = response::value(&store.mapping_stats_until(deadline)?)?;
    value["journal"] = response::value(&store.journal.metrics_until(deadline)?)?;
    value["snapshots"] = response::value(&store.snapshot_metrics())?;
    value["connections"] = response::value(&store.connection_metrics())?;
    Ok(value)
}
