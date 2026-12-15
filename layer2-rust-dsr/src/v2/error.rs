use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Contract(#[from] mfn_core::v2::ContractError),
    #[error(transparent)]
    Persistence(#[from] mfn_persistence::PersistenceError),
    #[error("invalid DSR canonical JSON")]
    Json(#[from] serde_json::Error),
    #[error("pool not found")]
    PoolNotFound,
    #[error("immutable vector descriptor conflict")]
    Conflict,
    #[error("canonical state capacity exhausted")]
    Capacity,
    #[error("request deadline exceeded; no incomplete success returned")]
    Deadline,
    #[error("invalid canonical DSR data")]
    InvalidRecord,
    #[error("the pool has no caller vector space, so no learned mapping")]
    NoVectorSpace,
    /// The store holds a mapping the configured one cannot use; what
    /// differs and the settings that open it.
    #[error("{0}")]
    MappingRefused(String),
    /// The store was written by an earlier format of layer 2 (format 1,
    /// which also kept memory records). It is not migrated.
    #[error(
        "layer 2 store written by an older format (format 1, which also kept memory records); \
         layer 2 now keeps only pools and learned mappings and does not migrate: move this \
         store aside and start layer 2 on an empty data directory"
    )]
    OlderFormat,
}

pub type Result<T> = std::result::Result<T, StoreError>;
