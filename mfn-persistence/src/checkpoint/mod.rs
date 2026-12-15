//! Per-owner LMDB checkpoints. Canonical rows belong to the calling layer.
mod batches;
mod builder;
mod candidate;
mod committed;
mod job_lock;
mod leases;
mod publish;
mod reader;
mod schedule;
mod transaction;

use crate::{CommitBoundary, Event};
pub(crate) use candidate::collect as collect_candidates;
pub use committed::CommittedSnapshot;
pub use leases::CheckpointLease;
pub(crate) use leases::PIN_DIRECTORY;
pub(crate) use reader::Reader;
use serde::{Deserialize, Serialize};
pub use transaction::CheckpointTxn;

/// Recovery streams checkpoint rows first, then only post-checkpoint effects.
pub enum Restore<'a> {
    Canonical {
        boundary: CommitBoundary,
        key: &'a [u8],
        value: &'a [u8],
    },
    Event(&'a Event),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Metadata {
    pub boundary: CommitBoundary,
    pub receipt_cutoff_us: u64,
}

const MAP_BYTES: usize = 4 * 1024 * 1024 * 1024;
const MAX_VALUE: usize = mfn_core::v2::MAX_FRAME_BYTES;
