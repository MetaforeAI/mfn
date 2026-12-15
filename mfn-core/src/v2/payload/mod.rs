//! Typed operation payloads. Envelope and capability checks stay in transport.
mod basic;
mod checkpoint;
mod dispatch;
mod intent;
mod memory;
mod turn;
mod turn_deep;
mod turn_ingest;
mod validate;

pub use basic::{Empty, OperationGet, Page, PoolDescriptor, PoolPut};
pub use checkpoint::CheckpointRef;
pub use intent::layer_intent;
pub use memory::{Embedding, MemoryPut, MemoryRef};
pub use turn::{
    RecallDecay, RecallLimits, RecallScope, RecallStanding, RecallWeights, RecallWindow,
    SessionKind, SubjectSeeding, TurnActor, TurnQuery, TurnRecall, TurnSession,
    DEFAULT_STANDING_LIMIT, DEFAULT_STANDING_MIN_SEMANTIC, MAX_SCOPE_ALTERNATIVES, MAX_SCOPE_TAGS,
    MAX_STANDING_LIMIT, MAX_STANDING_TAGS, MAX_UNION_LIMIT,
};
pub use turn_deep::{RecallDeep, DEFAULT_DEEP_LIMIT, DEFAULT_DEEP_MIN_SEMANTIC, MAX_DEEP_LIMIT};
pub use turn_ingest::{
    namespace_tag, Delivered, IngestMemory, IngestSubject, SubjectKind, TurnIngest,
    DERIVED_TAG_PREFIX, MAX_ASSOCIATION_KEYS, MAX_DELIVERED, MAX_INGEST_MEMORIES, MAX_INGEST_TAGS,
    MAX_SUBJECTS, MAX_SUBJECT_LABEL_BYTES, SUBJECT_RANGE_START,
};

#[derive(Debug, Clone)]
pub enum Action {
    Ping(Empty),
    HealthGet(Empty),
    StatsGet(Empty),
    PoolPut(PoolPut),
    PoolGet(Empty),
    PoolList(Page),
    PoolDelete(Empty),
    MemoryPut(MemoryPut),
    MemoryDelete(MemoryRef),
    MemoryPeek(MemoryRef),
    OperationGet(OperationGet),
    PauseWrites(Empty),
    ResumeWrites(Empty),
    Flush(Empty),
    Snapshot(Empty),
    CheckpointPin(CheckpointRef),
    CheckpointRelease(CheckpointRef),
    /// Coordinator-only composite read; no native layer owns it.
    TurnRecall(Box<TurnRecall>),
    /// Coordinator-only composite mutation; no native layer owns it.
    TurnIngest(Box<TurnIngest>),
    /// Gateway-only live reload and distribution status admin operations.
    EmbeddersReload(Empty),
    TlsReload(Empty),
    PeersReload(Empty),
    DistributionStatus(Empty),
}
