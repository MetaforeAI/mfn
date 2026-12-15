//! Learn and activate on the live store, and the figures `stats.get` reads.
//!
//! A learn takes the mutation gate, settles a retry by its operation ID
//! before any work, then computes the pool's next mapping on a copy outside
//! the state lock (every state writer holds the gate, so the mapping cannot
//! change underneath), refuses it as invalid when the rows it changed would
//! not install and restore (nothing is journalled), journals the changed
//! rows and installs the copy in the journal's apply step. A refused
//! admission leaves the state untouched.
use super::effect::MappingEffect;
use super::request::{intent, slices, ActivateRequest, LearnRequest, WarmRequest};
use super::{Learned, PoolMapping};
use crate::v2::mapping::{Event, MappingError};
use crate::v2::{effect::Effect, DsrStore, Result, StoreError};
use mfn_core::v2::{
    validate_pool_id, DsrMapping, OperationId, Receipt, VectorMode, VectorSpace, MAX_FRAME_BYTES,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Instant};

/// Room left in a journal frame for the event envelope around an effect.
const FRAME_MARGIN: usize = 64 * 1024;

/// An activation's readout and what produced it.
#[derive(Debug, Clone, Serialize)]
pub struct Activated {
    /// Unit length in the pool's space, or all zero when nothing is learned
    /// that it could point at.
    pub readout: Vec<f32>,
    /// What use has related to the input, the input's own winning units
    /// left out: unit length, orthogonal to the mapping's centre, so a
    /// stored embedding's cosine to it is positive on the related side;
    /// null when nothing related is learned.
    pub related: Option<Vec<f32>>,
    pub dimensions: usize,
    pub units: usize,
    /// Whether the mapping has learned from any event; when false a caller
    /// falls back to the raw input.
    pub learned: bool,
    pub events: u64,
    /// How `related` was produced: `"unlearned"`, `"abstained"`, `"covered"`,
    /// `"near"`, or `"contextual"`.
    pub mode: String,
    /// Support count backing the returned `related` readout (`0` when `related` is `None`).
    pub support: u32,
    /// Non-negative finite strength of the returned `related` readout (`0.0` when `related` is `None`).
    pub strength: f64,
    /// Best raw cosine between the query input and the matched units' rendered centres (`0.0` when absent).
    pub input_cosine: f64,
}

/// Result of `internal.mapping.warm`: in-RAM provisional warm-up, zero WAL writes.
#[derive(Debug, Clone, Serialize)]
pub struct Warmed {
    pub warmed: usize,
    pub units: usize,
    pub learned: bool,
    pub events: u64,
}

/// Every pool's mapping together, as installed.
#[derive(Debug, Clone, Serialize)]
pub struct MappingStats {
    pub variant: &'static str,
    pub mappings: usize,
    pub bytes: usize,
    pub units: usize,
    pub events: u64,
    /// Pool mappings holding learned state that this process discarded
    /// (at open with `MFN_DSR_MAPPING_MISMATCH=discard`, or by
    /// `internal.mapping.reset`); 0 after every open that discarded nothing.
    pub discarded: u64,
}

pub(super) fn mapping_error(_: MappingError) -> StoreError {
    StoreError::InvalidRecord
}

impl DsrStore {
    /// The pool's mapping (if any) and vector space, under the read lock.
    pub(super) fn mapping_of(
        &self,
        pool: &str,
        deadline: Instant,
    ) -> Result<(Option<Arc<Learned>>, VectorSpace)> {
        validate_pool_id(pool)?;
        let state = self
            .state
            .try_read_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let found = state.pools.get(pool).ok_or(StoreError::PoolNotFound)?;
        if found.descriptor.vector_space.mode != VectorMode::Caller {
            return Err(StoreError::NoVectorSpace);
        }
        let learned = found.mapping.as_ref().map(|m| Arc::clone(&m.learned));
        Ok((learned, found.descriptor.vector_space.clone()))
    }
}

impl DsrStore {
    /// `internal.mapping.learn`. Admission only; await the receipt.
    pub fn admit_mapping_learn_until(
        &self,
        pool: &str,
        request: &LearnRequest,
        id: OperationId,
        deadline: Instant,
    ) -> Result<Receipt> {
        validate_pool_id(pool)?;
        let request_sha256 = request.sha256(pool);
        let intent = intent(pool, &request_sha256);
        let gate = self
            .mutation
            .try_lock_until(deadline)
            .ok_or(StoreError::Deadline)?;
        if let Some(receipt) = self.journal.retry_until(id, &intent, deadline)? {
            return Ok(receipt);
        }
        let (payload, installed) = self.prepare_learn(pool, request, request_sha256, deadline)?;
        let mut state = self
            .state
            .try_write_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let old = state.mapping_charge(pool);
        let (next_bytes, pool_bytes) = state.mapping_bytes(pool, old, installed.charge)?;
        let mut replaced = None;
        let receipt = self
            .journal
            .admit_until(id, &intent, payload, deadline, |_| {
                replaced = state.install_mapping(pool, installed, next_bytes, pool_bytes);
            })?;
        drop(state);
        drop(gate);
        drop(replaced);
        Ok(receipt)
    }
}

impl DsrStore {
    /// The journal payload of one learn and the mapping it installs, computed
    /// on a copy; refused with `capacity` when the effect cannot fit a frame.
    fn prepare_learn(
        &self,
        pool: &str,
        request: &LearnRequest,
        request_sha256: String,
        deadline: Instant,
    ) -> Result<(serde_json::Value, PoolMapping)> {
        let (before, space) = self.mapping_of(pool, deadline)?;
        request.validate(&space)?;
        let next = self.next_mapping(pool, before.as_deref(), &space, request)?;
        let effect = MappingEffect::new(request_sha256, next.delta);
        if effect.json_bytes() > MAX_FRAME_BYTES - FRAME_MARGIN {
            return Err(StoreError::Capacity);
        }
        let payload = Effect::MappingLearn {
            pool_id: pool.to_owned(),
            learn: effect,
        }
        .encode()?;
        Ok((payload, PoolMapping::new(Arc::new(next.learned))))
    }
}

/// A pool's mapping after one learn and the rows that changed.
struct Next {
    learned: Learned,
    delta: crate::v2::mapping::Delta,
}

impl DsrStore {
    /// Learns on a copy: the delta against the current mapping, or every row
    /// of the new one for a pool's first learn (replay never builds a fresh
    /// mapping itself); refused as invalid when those rows would not restore.
    fn next_mapping(
        &self,
        pool: &str,
        before: Option<&Learned>,
        space: &VectorSpace,
        request: &LearnRequest,
    ) -> Result<Next> {
        let fresh = || Learned::fresh(self.mapping, pool, space.dimensions);
        let mut learned = match before {
            Some(current) => current.clone(),
            None => fresh().map_err(mapping_error)?,
        };
        for event in &request.events {
            let (context, used) = (slices(&event.context), slices(&event.used));
            learned.learn(&Event {
                input: &event.input,
                context: &context,
                used: &used,
            });
        }
        let durable_before = before.filter(|current| current.events() > 0);
        let delta = match durable_before {
            Some(current) => learned.delta(current).map_err(mapping_error)?,
            None => crate::v2::mapping::Delta {
                put: learned.rows(),
                delete: Vec::new(),
            },
        };
        // An acknowledged learn must never leave a store that cannot reopen.
        learned
            .check_delta(durable_before, &delta)
            .map_err(|_| StoreError::InvalidRecord)?;
        Ok(Next { learned, delta })
    }
}

impl DsrStore {
    /// `internal.mapping.activate`: read only. A pool that has learned
    /// nothing answers from the empty mapping it would start with.
    pub fn mapping_activate_until(
        &self,
        pool: &str,
        request: &ActivateRequest,
        deadline: Instant,
    ) -> Result<Activated> {
        let (current, space) = self.mapping_of(pool, deadline)?;
        request.validate(&space)?;
        let learned = match current {
            Some(learned) => learned,
            None => {
                let fresh = Learned::fresh(self.mapping, pool, space.dimensions);
                Arc::new(fresh.map_err(mapping_error)?)
            }
        };
        let context = slices(&request.context);
        let readout = learned
            .readout(&request.input, &context)
            .map_err(mapping_error)?;
        let relation = learned
            .relation_evidence(&request.input, &context)
            .map_err(mapping_error)?;
        Ok(Activated {
            readout,
            related: relation.related,
            dimensions: space.dimensions,
            units: learned.units(),
            learned: learned.events() > 0,
            events: learned.events(),
            mode: relation.mode.as_str().to_owned(),
            support: relation.support,
            strength: relation.strength,
            input_cosine: relation.input_cosine,
        })
    }
}

impl DsrStore {
    /// `internal.mapping.warm`: replays externally held embeddings into the
    /// pool's in-RAM provisional buffer with zero WAL writes and without
    /// modifying committed events, relations, or saved rows.
    pub fn mapping_warm_until(
        &self,
        pool: &str,
        request: &WarmRequest,
        deadline: Instant,
    ) -> Result<Warmed> {
        validate_pool_id(pool)?;
        let gate = self
            .mutation
            .try_lock_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let (before, space) = self.mapping_of(pool, deadline)?;
        request.validate(&space)?;
        let mut learned = match before.as_deref() {
            Some(current) => current.clone(),
            None => Learned::fresh(self.mapping, pool, space.dimensions).map_err(mapping_error)?,
        };
        let refs = slices(&request.embeddings);
        let warmed = learned.warm_embeddings(&refs);
        let (units, events) = (learned.units(), learned.events());
        let mut state = self
            .state
            .try_write_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let charge = state.mapping_charge(pool);
        let found = state.pools.get_mut(pool).ok_or(StoreError::PoolNotFound)?;
        let replaced = found.mapping.replace(PoolMapping {
            learned: Arc::new(learned),
            charge,
            units,
            events,
        });
        drop(state);
        drop(gate);
        drop(replaced);
        Ok(Warmed {
            warmed,
            units,
            learned: events > 0,
            events,
        })
    }
}

impl DsrStore {
    pub fn mapping_choice(&self) -> DsrMapping {
        self.mapping
    }

    /// Sums of the figures stored with each mapping; nothing is scanned or
    /// hashed under the lock.
    pub fn mapping_stats_until(&self, deadline: Instant) -> Result<MappingStats> {
        let variant = super::variant_name(self.mapping);
        let state = self
            .state
            .try_read_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let mut stats = MappingStats {
            variant,
            mappings: 0,
            bytes: 0,
            units: 0,
            events: 0,
            discarded: state.discarded,
        };
        for mapping in state
            .pools
            .values()
            .filter_map(|pool| pool.mapping.as_ref())
            .filter(|mapping| mapping.events > 0)
        {
            stats.mappings += 1;
            stats.bytes += mapping.charge;
            stats.units += mapping.units;
            stats.events += mapping.events;
        }
        Ok(stats)
    }

    /// Hex SHA-256 of the pool's saved mapping, hashed after the lock is
    /// released; `None` before its first learn. For checks, not for stats.
    pub fn mapping_digest_until(&self, pool: &str, deadline: Instant) -> Result<Option<String>> {
        let (learned, _) = self.mapping_of(pool, deadline)?;
        Ok(learned
            .filter(|learned| learned.events() > 0)
            .map(|learned| {
                let digest = Sha256::digest(learned.save());
                digest.iter().map(|byte| format!("{byte:02x}")).collect()
            }))
    }
}
