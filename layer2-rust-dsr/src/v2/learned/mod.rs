//! Layer 2's learned mapping inside the store (`MFN_DSR_MAPPING`).
//!
//! One mapping per caller vector pool, its dimension the pool's, seeded from
//! the pool id, created by the pool's first learn. It is layer 2's own slice
//! of the store: it holds units and the connections use strengthened, never
//! a memory, a memory id or a memory's embedding (see `super::mapping`).
//! Durable as absolute rows: a learn journals the rows it changed, the
//! checkpoint keeps every row, and recovery installs rows without learning.
//! Rows the configured mapping cannot use are held, never installed (see
//! `held`); a discard drops them durably (see `discard`).
mod admit;
mod discard;
mod effect;
pub(super) mod held;
mod request;
pub(super) mod rows;

pub use admit::{Activated, MappingStats, Warmed};
pub(super) use effect::MappingEffect;
pub use request::{ActivateRequest, LearnEvent, LearnRequest, ResetRequest, WarmRequest};

use super::mapping::associative::{Associative, Mode};
use super::mapping::grown::{Grown, GrownConfig};
use super::mapping::rows::SetupPart;
use super::mapping::sparse::{Sparse, SparseConfig};
use super::mapping::{
    Delta, Event, Mapping, MappingError, RelationReadout, Row, RowShape, RowState,
};
use mfn_core::v2::DsrMapping;
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Fixed allocation charge of one pool's mapping on top of its rows.
const BASE_CHARGE: usize = 1024;
/// Allocation charge per row on top of its key and value bytes.
const ROW_CHARGE: usize = 64;

/// One pool's mapping, of the configured variant.
#[derive(Clone)]
pub(super) enum Learned {
    Grown(Grown),
    Sparse(Sparse),
    Associative(Associative),
}

/// Runs `$body` with `$state` bound to the variant's state.
macro_rules! each {
    ($learned:expr, $state:ident => $body:expr) => {
        match $learned {
            Learned::Grown($state) => $body,
            Learned::Sparse($state) => $body,
            Learned::Associative($state) => $body,
        }
    };
}

/// A pool's mapping and the figures `stats.get` reads, computed when the
/// mapping was installed so no read ever scans the slice.
pub(super) struct PoolMapping {
    pub learned: Arc<Learned>,
    pub charge: usize,
    pub units: usize,
    pub events: u64,
}

impl PoolMapping {
    pub fn new(learned: Arc<Learned>) -> Self {
        Self {
            charge: learned.charge(),
            units: learned.units(),
            events: learned.events(),
            learned,
        }
    }
}

/// The seed of a pool's mapping: the first eight bytes of SHA-256 over a
/// fixed label and the pool id, little-endian.
pub(in crate::v2) fn seed(pool: &str) -> u64 {
    let mut hash = Sha256::new();
    hash.update(b"MFN-L2-MAPPING-SEED-1\0");
    hash.update(pool.as_bytes());
    let digest = hash.finalize();
    u64::from_le_bytes(digest[..8].try_into().expect("eight bytes"))
}

/// The setting's name as `MFN_DSR_MAPPING` spells it.
pub(super) fn variant_name(choice: DsrMapping) -> &'static str {
    match choice {
        DsrMapping::Grown => "grown",
        DsrMapping::Sparse => "sparse",
        DsrMapping::Linear => "linear",
        DsrMapping::Mlp => "mlp",
    }
}

impl Learned {
    /// The variant whose header row `header` is, if it is one.
    pub fn header_variant(header: &[u8]) -> Option<DsrMapping> {
        if Grown::declared_rows(header).is_ok() {
            Some(DsrMapping::Grown)
        } else if Sparse::declared_rows(header).is_ok() {
            Some(DsrMapping::Sparse)
        } else {
            Associative::header_mode(header)
                .ok()
                .map(|mode| match mode {
                    Mode::Linear => DsrMapping::Linear,
                    Mode::Mlp => DsrMapping::Mlp,
                })
        }
    }

    /// The part of the setup a header row of this variant differs in.
    pub fn header_differs(&self, header: &[u8]) -> Result<Option<SetupPart>, MappingError> {
        each!(self, state => state.header_differs(header))
    }
}

impl Learned {
    /// The empty mapping a pool starts with.
    pub fn fresh(choice: DsrMapping, pool: &str, dimensions: usize) -> Result<Self, MappingError> {
        let seed = seed(pool);
        match choice {
            DsrMapping::Grown => {
                Grown::new(GrownConfig::for_dimensions(dimensions), seed).map(Self::Grown)
            }
            DsrMapping::Sparse => {
                Sparse::new(SparseConfig::for_dimensions(dimensions), seed).map(Self::Sparse)
            }
            DsrMapping::Linear => {
                Associative::new(Mode::Linear, dimensions, seed).map(Self::Associative)
            }
            DsrMapping::Mlp => Associative::new(Mode::Mlp, dimensions, seed).map(Self::Associative),
        }
    }

    pub fn readout(&self, input: &[f32], context: &[&[f32]]) -> Result<Vec<f32>, MappingError> {
        each!(self, state => state.readout(input, context))
    }

    pub fn relation_evidence(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Result<RelationReadout, MappingError> {
        each!(self, state => state.relation_evidence(input, context))
    }

    pub fn learn(&mut self, event: &Event) {
        each!(self, state => state.learn(event))
    }

    pub fn warm_embeddings(&mut self, inputs: &[&[f32]]) -> usize {
        each!(self, state => state.warm_embeddings(inputs))
    }
}

impl Learned {
    pub fn events(&self) -> u64 {
        each!(self, state => state.learned_events())
    }

    pub fn units(&self) -> usize {
        each!(self, state => state.units())
    }

    /// Row bytes plus a fixed charge per row and per mapping.
    pub fn charge(&self) -> usize {
        each!(self, state => BASE_CHARGE + state.row_bytes() + ROW_CHARGE * state.row_count())
    }

    pub fn rows(&self) -> Vec<Row> {
        each!(self, state => state.rows())
    }

    pub fn save(&self) -> Vec<u8> {
        each!(self, state => state.save())
    }

    pub fn validate(&self) -> Result<(), MappingError> {
        each!(self, state => state.validate())
    }

    pub fn row_count(&self) -> usize {
        each!(self, state => state.row_count())
    }
}

impl Learned {
    /// The rows of `self` that differ from `before`, of the same variant.
    pub fn delta(&self, before: &Self) -> Result<Delta, MappingError> {
        match (self, before) {
            (Self::Grown(now), Self::Grown(was)) => Ok(now.delta(was)),
            (Self::Sparse(now), Self::Sparse(was)) => Ok(now.delta(was)),
            (Self::Associative(now), Self::Associative(was)) if now.same_setup(was) => {
                Ok(now.delta(was))
            }
            _ => Err(MappingError::SetupMismatch),
        }
    }

    /// Whether `delta` (from `self.delta(before)`, or every row of a pool's
    /// first mapping) would install and restore; see `RowState::check_delta`.
    pub fn check_delta(&self, before: Option<&Self>, delta: &Delta) -> Result<(), MappingError> {
        match (self, before) {
            (Self::Grown(now), None) => now.check_delta(None, delta),
            (Self::Grown(now), Some(Self::Grown(was))) => now.check_delta(Some(was), delta),
            (Self::Associative(now), None) => now.check_delta(None, delta),
            (Self::Associative(now), Some(Self::Associative(was))) if now.same_setup(was) => {
                now.check_delta(Some(was), delta)
            }
            (Self::Sparse(now), None) => now.check_delta(None, delta),
            (Self::Sparse(now), Some(Self::Sparse(was))) => now.check_delta(Some(was), delta),
            _ => Err(MappingError::SetupMismatch),
        }
    }
}

impl Learned {
    /// A state of this one's setup holding only what `header` says.
    pub fn blank_from(&self, header: &[u8]) -> Result<Self, MappingError> {
        match self {
            Self::Grown(state) => state.blank_from(header).map(Self::Grown),
            Self::Sparse(state) => state.blank_from(header).map(Self::Sparse),
            Self::Associative(state) => state.blank_from(header).map(Self::Associative),
        }
    }

    pub fn put_row(&mut self, key: &[u8], value: &[u8]) -> Result<(), MappingError> {
        each!(self, state => state.put_row(key, value))
    }

    pub fn apply(&mut self, delta: &Delta) -> Result<(), MappingError> {
        each!(self, state => super::mapping::rows::apply(state, delta))
    }

    /// The row count a header row of this variant declares.
    pub fn declared_rows(&self, header: &[u8]) -> Result<usize, MappingError> {
        match self {
            Self::Grown(_) => Grown::declared_rows(header),
            Self::Sparse(_) => Sparse::declared_rows(header),
            Self::Associative(_) => Associative::declared_rows(header),
        }
    }
}
