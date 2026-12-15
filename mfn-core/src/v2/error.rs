use thiserror::Error;

/// Domain validation failure. Never includes raw memory content.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ContractError {
    #[error("invalid identifier: {0}")]
    Identifier(&'static str),
    #[error("invalid vector: {0}")]
    Vector(&'static str),
    #[error("invalid retention: {0}")]
    Retention(&'static str),
    #[error("unknown operation")]
    UnknownOperation,
    #[error("operation unsupported by layer")]
    UnsupportedOperation,
    #[error("operation ID is expired")]
    ExpiredOperation,
    #[error("operation ID is too far in the future")]
    FutureOperation,
    #[error("invalid configuration: {0}")]
    Config(&'static str),
    #[error("JSON exceeds its byte, collection, node or depth bound")]
    PayloadTooLarge,
    #[error("JSON serialization failed")]
    Serialization,
    #[error("invalid JSON payload")]
    InvalidJson,
}

pub type Result<T> = std::result::Result<T, ContractError>;
