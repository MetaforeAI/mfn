//! Recovery and checkpoint reconstruction (Format 5).
//! Events replay through prepare/apply; checkpoints fold committed effects
//! directly into LMDB rows without touching live state.
use super::{
    effect::Effect,
    rows::{self, Row},
    shape::{increments, ContextSig, Increment},
    state::State,
    PsrStore, Result, StoreError,
};
use mfn_persistence::{
    checkpoint::{CheckpointTxn, Restore},
    Event, Manifest, PersistenceError,
};

pub(super) fn restore(state: &mut State, item: Restore<'_>) -> mfn_persistence::Result<()> {
    let result = match item {
        Restore::Event(event) => Effect::decode(&event.payload).and_then(|e| state.replay(e)),
        Restore::Canonical { key, value, .. } => Row::decode(value).and_then(|row| {
            if row.key() != key {
                return Err(StoreError::InvalidRecord);
            }
            state.restore_row(row)
        }),
    };
    result.map_err(persistence)
}

fn persistence(error: StoreError) -> PersistenceError {
    match error {
        StoreError::Legacy => PersistenceError::LegacyStorage,
        StoreError::Capacity => PersistenceError::Capacity,
        _ => PersistenceError::Corrupt("PSR shape state"),
    }
}

fn apply(txn: &mut CheckpointTxn<'_>, event: &Event) -> mfn_persistence::Result<()> {
    let effect = Effect::decode(&event.payload).map_err(persistence)?;
    match &effect {
        Effect::PoolPut {
            pool_id,
            descriptor,
            budget_bytes,
        } => {
            let (observations, evicted) = counters(txn, pool_id)?;
            let row = Row::Pool {
                pool_id: pool_id.clone(),
                descriptor: descriptor.clone(),
                budget_bytes: *budget_bytes,
                observations,
                evicted,
            };
            put(txn, &row)
        }
        Effect::PoolDelete { pool_id } => {
            txn.delete(&rows::pool_key(pool_id))?;
            txn.delete_prefix(&rows::context_prefix(pool_id))?;
            txn.delete_prefix(&rows::shape_prefix(pool_id))
        }
        Effect::ShapeObserve { .. } => observe(txn, &effect),
    }
}

fn observe(txn: &mut CheckpointTxn<'_>, effect: &Effect) -> mfn_persistence::Result<()> {
    let graph = effect.graph().map_err(persistence)?;
    let Effect::ShapeObserve {
        pool_id,
        occurred_at_us,
        extends,
        evicted,
        dropped,
        ..
    } = effect
    else {
        return Err(PersistenceError::Corrupt("PSR observe effect"));
    };
    bump_pool(txn, pool_id, evicted.len() as u64)?;
    for inc in increments(&graph, *extends) {
        count_shape(txn, pool_id, &inc, *occurred_at_us)?;
    }
    for victim in evicted {
        txn.delete(&rows::shape_key(pool_id, victim))?;
    }
    for context in dropped {
        txn.delete(&rows::context_key(pool_id, context))?;
    }
    Ok(())
}

fn bump_pool(
    txn: &mut CheckpointTxn<'_>,
    pool_id: &str,
    evicted_count: u64,
) -> mfn_persistence::Result<()> {
    let mut pool = read(txn, &rows::pool_key(pool_id))?.ok_or(missing())?;
    if let Row::Pool {
        observations,
        evicted,
        ..
    } = &mut pool
    {
        *observations += 1;
        *evicted += evicted_count;
    }
    put(txn, &pool)
}

fn count_shape(
    txn: &mut CheckpointTxn<'_>,
    pool_id: &str,
    inc: &Increment,
    seen_us: u64,
) -> mfn_persistence::Result<()> {
    bump_context(txn, pool_id, inc.key.context, inc.times)?;
    let key = rows::shape_key(pool_id, &inc.key);
    let row = match read(txn, &key)? {
        Some(Row::Shape {
            pool_id,
            context,
            attach,
            support,
            last_seen_us,
        }) => Row::Shape {
            pool_id,
            context,
            attach,
            support: support.saturating_add(inc.times),
            last_seen_us: last_seen_us.max(seen_us),
        },
        Some(_) => return Err(PersistenceError::Corrupt("PSR shape row")),
        None => Row::Shape {
            pool_id: pool_id.to_owned(),
            context: inc.key.context,
            attach: inc.key.attach,
            support: inc.times,
            last_seen_us: seen_us,
        },
    };
    put(txn, &row)
}

fn bump_context(
    txn: &mut CheckpointTxn<'_>,
    pool_id: &str,
    context: ContextSig,
    times: u64,
) -> mfn_persistence::Result<()> {
    let key = rows::context_key(pool_id, &context);
    let total_observations = match read(txn, &key)? {
        Some(Row::Context {
            total_observations, ..
        }) => total_observations.saturating_add(times),
        Some(_) => return Err(PersistenceError::Corrupt("PSR context row")),
        None => times,
    };
    put(
        txn,
        &Row::Context {
            pool_id: pool_id.to_owned(),
            context,
            total_observations,
        },
    )
}

fn counters(txn: &CheckpointTxn<'_>, pool_id: &str) -> mfn_persistence::Result<(u64, u64)> {
    match read(txn, &rows::pool_key(pool_id))? {
        Some(Row::Pool {
            observations,
            evicted,
            ..
        }) => Ok((observations, evicted)),
        _ => Ok((0, 0)),
    }
}

fn read(txn: &CheckpointTxn<'_>, key: &[u8]) -> mfn_persistence::Result<Option<Row>> {
    txn.get(key)?
        .map(|bytes| Row::decode(bytes).map_err(persistence))
        .transpose()
}

fn put(txn: &mut CheckpointTxn<'_>, row: &Row) -> mfn_persistence::Result<()> {
    let bytes = row.encode().map_err(persistence)?;
    txn.put(&row.key(), &bytes)
}

fn missing() -> PersistenceError {
    PersistenceError::Corrupt("PSR observation for a missing pool")
}

impl PsrStore {
    pub fn checkpoint(&self) -> Result<Manifest> {
        self.checkpoint_until(std::time::Instant::now() + std::time::Duration::from_secs(300))
    }
}

impl PsrStore {
    pub fn checkpoint_until(&self, deadline: std::time::Instant) -> Result<Manifest> {
        let result = self
            .journal
            .checkpoint_until(&self.engine_root, deadline, apply);
        self.snapshots.record(&result);
        Ok(result?)
    }
}

impl PsrStore {
    pub fn checkpoint_due(&self, now: u64) -> Result<bool> {
        Ok(self.journal.checkpoint_due(now)?)
    }
}

impl PsrStore {
    pub fn pin_checkpoint_until(
        &self,
        lease: uuid::Uuid,
        deadline: std::time::Instant,
    ) -> Result<mfn_persistence::checkpoint::CheckpointLease> {
        Ok(self.journal.pin_checkpoint_until(lease, deadline)?)
    }
}

impl PsrStore {
    pub fn release_checkpoint_until(
        &self,
        lease: uuid::Uuid,
        deadline: std::time::Instant,
    ) -> Result<()> {
        Ok(self.journal.release_checkpoint_until(lease, deadline)?)
    }
}
