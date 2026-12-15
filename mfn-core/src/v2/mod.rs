//! Shared, transport-independent v2 contracts.

mod canonical;
mod config;
pub mod distribution;
mod error;
mod ids;
mod json;
mod lifecycle;
mod operation;
pub mod payload;
mod receipt;
mod record;
mod retention;
mod strict_json;
mod vectors;

pub use canonical::canonical_intent_hash;
pub use config::{
    DsrMapping, DsrMappingMismatch, RuntimeConfig, TopologyMode, CONTROL_CHECKPOINT_DEADLINE_KEY,
    DEFAULT_CONTROL_CHECKPOINT_DEADLINE, DEFAULT_PEER_MAX_INFLIGHT, DSR_MAPPING_KEY,
    DSR_MAPPING_MISMATCH_KEY,
};
pub use distribution::{
    is_valid_node_id, tombstone_wins, CausalKey, ColdRecallPolicy, DistributionError,
    DistributionMode, EngineMode, PoolDistribution, PoolEmbedPinEntry, PoolEmbedPins,
    PoolPeerBinding, PoolPeerRole, PoolZoning, ReplicationEnvelope, ReplicationKind,
    ReplicationMode, DEFAULT_COLD_MAX_AGE_HOURS, DEFAULT_HOT_MAX_AGE_HOURS,
    DEFAULT_HOT_MAX_MEMORIES, DEFAULT_MIN_COLD_REPLICAS, DEFAULT_WARM_MAX_AGE_HOURS,
    REPLICATION_FORMAT_VERSION,
};
pub use error::{ContractError, Result};
pub use ids::{validate_pool_id, MemoryId, OperationId};
pub use json::{bounded_json, frame_json};
pub use lifecycle::{ExpiryCandidate, OperatorResolution, ResolutionAction};
pub use operation::{operations, Operation};
pub use receipt::{Durability, Receipt, ReceiptState};
pub use record::{ContentRevision, Provenance, ReceiptIdentity};
pub use retention::Retention;
pub use strict_json::{
    check_frame, strict_json, MAX_JSON_ARRAY, MAX_JSON_DEPTH, MAX_JSON_NODES, MAX_JSON_OBJECT,
};
pub use vectors::{VectorMode, VectorSpace};

/// Maximum encoded JSON frame bytes, excluding the length prefix.
pub const MAX_FRAME_BYTES: usize = 10 * 1024 * 1024;
/// Default request deadline in milliseconds.
pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;
/// Maximum result count admitted by a v2 operation.
pub const MAX_TOP_K: usize = 100;
/// Maximum vector dimensions admitted by a v2 pool.
pub const MAX_VECTOR_DIMENSION: usize = 8_192;
/// Approved first-release canonical state budget per layer; no eviction.
pub const MAX_CANONICAL_BYTES: usize = 1024 * 1024 * 1024;
/// Receipt retention and mutation retry window in microseconds.
pub const OPERATION_WINDOW_US: u64 = 7 * 24 * 60 * 60 * 1_000_000;
