use thiserror::Error;

#[derive(Debug, Error)]
pub enum PersistenceError {
    #[error("LMDB checkpoint failed: {0}")]
    Lmdb(#[from] lmdb::Error),
    #[error("checkpoint reconstruction already running")]
    SnapshotBusy,
    #[error("checkpoint lease capacity exhausted; release a completed lease")]
    PinCapacity,
    #[error("persistence I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid journal JSON")]
    Json(#[from] serde_json::Error),
    #[error("journal corruption: {0}")]
    Corrupt(&'static str),
    #[error("unsupported legacy storage; preserve and back up before upgrade")]
    LegacyStorage,
    #[error("storage already owned by another writer")]
    Locked,
    #[error("invalid configuration: {0}")]
    Config(&'static str),
    #[error("persistence admission capacity exhausted")]
    Capacity,
    #[error("operation ID reused with different payload")]
    Conflict,
    #[error("writer failed; restart requires recovery")]
    WriterFailed,
    #[error("writer admission closed")]
    Closed,
    #[error("writer admission paused")]
    Paused,
    #[error("commit barrier deadline exceeded")]
    BarrierTimeout,
    #[error("admission deadline exceeded")]
    Deadline,
    #[error("shutdown deadline exceeded")]
    ShutdownTimeout,
    #[error("internal persistence lock poisoned")]
    Poisoned,
    #[error(transparent)]
    Contract(#[from] mfn_core::v2::ContractError),
}

pub type Result<T> = std::result::Result<T, PersistenceError>;
