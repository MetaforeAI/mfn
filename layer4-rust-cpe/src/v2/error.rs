use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Contract(#[from] mfn_core::v2::ContractError),
    #[error(transparent)]
    Persistence(#[from] mfn_persistence::PersistenceError),
    #[error("invalid canonical CPE JSON")]
    Json(#[from] serde_json::Error),
    #[error("pool not found")]
    PoolNotFound,
    #[error("immutable pool descriptor conflict")]
    Conflict,
    #[error("canonical state capacity exhausted")]
    Capacity,
    #[error("request deadline exceeded; no incomplete success returned")]
    Deadline,
    #[error("invalid canonical CPE record")]
    InvalidRecord,
    #[error(
        "layer 4 store format 1 (label observations) is retired and not migrated; \
         open layer 4 on an empty directory"
    )]
    RetiredFormat,
    #[error("CPE evidence guard changed")]
    EvidenceChanged,
    #[error("response exceeds the frame budget; narrow the request")]
    ResponseTooLarge,
}

pub type Result<T> = std::result::Result<T, StoreError>;
