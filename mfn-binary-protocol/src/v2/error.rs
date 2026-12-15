use std::fmt;

#[derive(Debug)]
pub enum ProtocolError {
    InvalidLength(usize),
    UnsupportedVersion(u8),
    InvalidEnvelope(&'static str),
    Correlation,
    Json(serde_json::Error),
    Io(std::io::Error),
    Contract(mfn_core::v2::ContractError),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength(size) => write!(formatter, "invalid frame length: {size}"),
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported protocol version: {version}")
            }
            Self::InvalidEnvelope(field) => write!(formatter, "invalid envelope field: {field}"),
            Self::Correlation => write!(formatter, "response correlation mismatch"),
            Self::Json(_) => write!(formatter, "invalid JSON payload"),
            Self::Io(error) => write!(formatter, "transport I/O error: {error}"),
            Self::Contract(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for ProtocolError {}
impl From<std::io::Error> for ProtocolError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<serde_json::Error> for ProtocolError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}
impl From<mfn_core::v2::ContractError> for ProtocolError {
    fn from(error: mfn_core::v2::ContractError) -> Self {
        Self::Contract(error)
    }
}
pub type Result<T> = std::result::Result<T, ProtocolError>;
