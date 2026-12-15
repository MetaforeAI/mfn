use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error(transparent)]
    Contract(#[from] mfn_core::v2::ContractError),
    #[error(transparent)]
    Persistence(#[from] mfn_persistence::PersistenceError),
    #[error(transparent)]
    Shape(#[from] super::shape::ShapeError),
    #[error("invalid PSR canonical JSON")]
    Json(#[from] serde_json::Error),
    #[error("pool not found")]
    PoolNotFound,
    #[error("immutable pool descriptor conflict")]
    Conflict,
    #[error("canonical state capacity exhausted")]
    Capacity,
    #[error("request deadline exceeded; no partial success")]
    Deadline,
    #[error("invalid canonical PSR record")]
    InvalidRecord,
    #[error(
        "layer 5 store holds an earlier format (1: patterns, 2: shapes without extends, \
         3: JSON eviction lists, 4: layer-2 coded shapes); this build reads format 5 \
         only and does not migrate it"
    )]
    Legacy,
}

pub type Result<T> = std::result::Result<T, StoreError>;
