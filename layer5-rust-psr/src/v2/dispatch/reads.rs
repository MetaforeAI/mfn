use super::{response, PsrStore, StoreError};
use mfn_core::v2::payload::Action;
use serde_json::{json, Value};
use std::time::Instant;

pub(super) fn execute(
    store: &PsrStore,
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
    store: &PsrStore,
    pool: Option<&str>,
    action: Action,
    deadline: Instant,
) -> anyhow::Result<Value> {
    match action {
        Action::Ping(_) => Ok(json!({"layer": 5, "protocol_version": 2})),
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
        _ => anyhow::bail!("unsupported dispatch action"),
    }
}

pub(super) fn required(pool: Option<&str>) -> anyhow::Result<&str> {
    pool.ok_or_else(|| anyhow::anyhow!("missing validated pool"))
}

fn health(store: &PsrStore, deadline: Instant) -> anyhow::Result<Value> {
    let journal = store.journal.metrics_until(deadline)?;
    let writer = !journal.writer_failed && !journal.admission_closed && !journal.writer_stopped;
    let snapshots = store.snapshot_metrics();
    let blockers: Vec<_> = [
        (!writer, "writer_unhealthy"),
        (journal.admission_paused, "admission_paused"),
        (
            !snapshots.healthy || !snapshots.scheduler_running,
            "snapshot_unhealthy",
        ),
    ]
    .into_iter()
    .filter_map(|(blocked, reason)| blocked.then_some(reason))
    .collect();
    Ok(json!({ "layer": 5, "protocol_version": 2,
        "recovery_complete":true,
        "runtime_healthy":snapshots.scheduler_running&&snapshots.healthy,
        "writer_healthy": writer,
        "admission_paused": journal.admission_paused, "ready": blockers.is_empty(), "capabilities": super::SERVED,
        "internal_capabilities": super::INTERNAL,
        "snapshot_healthy": snapshots.healthy, "snapshot_scheduler_running":snapshots.scheduler_running,
        "internal_connection_failures": store.connection_metrics().internal_failures,
        "readiness_blockers": blockers }))
}

fn stats(store: &PsrStore, deadline: Instant) -> anyhow::Result<Value> {
    let mut value = response::value(&store.stats_until(deadline)?)?;
    value["journal"] = response::value(&store.journal.metrics_until(deadline)?)?;
    value["snapshots"] = response::value(&store.snapshot_metrics())?;
    value["connections"] = response::value(&store.connection_metrics())?;
    Ok(value)
}
