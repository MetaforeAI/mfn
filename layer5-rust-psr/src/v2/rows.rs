//! LMDB checkpoint rows, Format 5.
//! One row per pool (`descriptor`, `budget_bytes`, `observations`, `evicted`),
//! per `ContextSig` (`total_observations`), and per `ShapeKey` (`support`,
//! `last_seen_us`). Key prefixes sort pools (0) before contexts (1) before
//! shapes (2), so restore always encounters each owner before its children.
use super::{
    effect::{self, FORMAT},
    shape::{AttachSig, ContextSig, ShapeKey, ShapeStats},
    state::State,
    Result, StoreError,
};
use mfn_core::v2::payload::PoolDescriptor;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Row {
    Pool {
        pool_id: String,
        descriptor: PoolDescriptor,
        budget_bytes: usize,
        observations: u64,
        evicted: u64,
    },
    Context {
        pool_id: String,
        context: ContextSig,
        total_observations: u64,
    },
    Shape {
        pool_id: String,
        context: ContextSig,
        attach: AttachSig,
        support: u64,
        last_seen_us: u64,
    },
}

pub(super) fn pool_key(pool: &str) -> Vec<u8> {
    let mut key = vec![0];
    key.extend_from_slice(pool.as_bytes());
    key
}

pub(super) fn context_prefix(pool: &str) -> Vec<u8> {
    prefix(1, pool)
}

pub(super) fn shape_prefix(pool: &str) -> Vec<u8> {
    prefix(2, pool)
}

fn prefix(kind: u8, pool: &str) -> Vec<u8> {
    let mut key = vec![kind];
    key.extend_from_slice(pool.as_bytes());
    key.push(0);
    key
}

pub(super) fn context_key(pool: &str, context: &ContextSig) -> Vec<u8> {
    let mut key = context_prefix(pool);
    key.extend_from_slice(&context.key());
    key
}

pub(super) fn shape_key(pool: &str, shape: &ShapeKey) -> Vec<u8> {
    let mut key = shape_prefix(pool);
    key.extend_from_slice(&shape.key());
    key
}

impl Row {
    pub fn key(&self) -> Vec<u8> {
        match self {
            Self::Pool { pool_id, .. } => pool_key(pool_id),
            Self::Context {
                pool_id, context, ..
            } => context_key(pool_id, context),
            Self::Shape {
                pool_id,
                context,
                attach,
                ..
            } => shape_key(
                pool_id,
                &ShapeKey {
                    context: *context,
                    attach: *attach,
                },
            ),
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut value = serde_json::to_value(self)?;
        value["format_version"] = serde_json::json!(FORMAT);
        Ok(mfn_core::v2::frame_json(&value)?)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let value: serde_json::Value = mfn_core::v2::strict_json(bytes)?;
        let mut canonical = effect::format(&value)?.clone();
        canonical
            .as_object_mut()
            .ok_or(StoreError::InvalidRecord)?
            .remove("format_version");
        Ok(serde_json::from_value(canonical)?)
    }
}

impl State {
    /// Installs one Format-5 checkpoint row.
    pub fn restore_row(&mut self, row: Row) -> Result<()> {
        match row {
            Row::Pool {
                pool_id,
                descriptor,
                budget_bytes,
                observations,
                evicted,
            } => {
                let change = self.prepare(effect::Effect::PoolPut {
                    pool_id: pool_id.clone(),
                    descriptor,
                    budget_bytes,
                })?;
                drop(self.apply(change));
                let pool = self
                    .pools
                    .get_mut(&pool_id)
                    .ok_or(StoreError::InvalidRecord)?;
                pool.observations = observations;
                pool.evicted = evicted;
                Ok(())
            }
            Row::Context {
                pool_id,
                context,
                total_observations,
            } => {
                let pool = self
                    .pools
                    .get_mut(&pool_id)
                    .ok_or(StoreError::InvalidRecord)?;
                Ok(pool
                    .table
                    .restore_context(context, total_observations, pool.budget)?)
            }
            shape @ Row::Shape { .. } => self.restore_shape(shape),
        }
    }
}

impl State {
    fn restore_shape(&mut self, row: Row) -> Result<()> {
        let Row::Shape {
            pool_id,
            context,
            attach,
            support,
            last_seen_us,
        } = row
        else {
            return Err(StoreError::InvalidRecord);
        };
        let pool = self
            .pools
            .get_mut(&pool_id)
            .ok_or(StoreError::InvalidRecord)?;
        let key = ShapeKey { context, attach };
        let stats = ShapeStats {
            support,
            last_seen_us,
        };
        Ok(pool.table.restore_shape(key, stats, pool.budget)?)
    }
}
