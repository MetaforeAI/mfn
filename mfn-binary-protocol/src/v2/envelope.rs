use super::{ProtocolError, Result};
use mfn_core::v2::{validate_pool_id, Durability, Operation, OperationId, Receipt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u8,
    pub request_id: String,
    pub operation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool_id: Option<String>,
    pub payload: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<OperationId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub durability: Option<Durability>,
}

impl Request {
    pub fn validate(&self, layer: u8, now_us: u64) -> Result<()> {
        self.decode_action(layer, now_us).map(|_| ())
    }

    /// Validate the envelope and retain the typed action instead of decoding it
    /// again at dispatch. All defaults and f32 fields are normalized here.
    pub fn decode_action(&self, layer: u8, now_us: u64) -> Result<mfn_core::v2::payload::Action> {
        validate_common(self.version, &self.request_id)?;
        let operation = Operation::lookup(&self.operation)?;
        operation.validate_layer(layer)?;
        self.validate_scope(operation)?;
        if !self.payload.is_object() {
            return Err(ProtocolError::InvalidEnvelope("payload"));
        }
        if self
            .timeout_ms
            .is_some_and(|time| time == 0 || time > 30_000)
        {
            return Err(ProtocolError::InvalidEnvelope("timeout_ms"));
        }
        if operation.mutation {
            let id = self
                .operation_id
                .ok_or(ProtocolError::InvalidEnvelope("operation_id"))?;
            id.validate_at(now_us)?;
        }
        Ok(mfn_core::v2::payload::Action::decode_for(
            &self.operation,
            &self.payload,
            layer,
        )?)
    }
}

impl Request {
    fn validate_scope(&self, operation: &Operation) -> Result<()> {
        if operation.pool != self.pool_id.is_some() {
            return Err(ProtocolError::InvalidEnvelope("pool_id"));
        }
        if let Some(pool) = &self.pool_id {
            validate_pool_id(pool)?;
        }
        if !operation.mutation && (self.operation_id.is_some() || self.durability.is_some()) {
            return Err(ProtocolError::InvalidEnvelope(
                "read carries mutation fields",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Accepted,
    Pending,
    Committed,
    Partial,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub version: u8,
    pub request_id: String,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<WireError>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receipts: Vec<Receipt>,
}

impl Response {
    pub fn validate_for(&self, request_id: &str) -> Result<()> {
        validate_common(self.version, &self.request_id)?;
        if self.request_id != request_id {
            return Err(ProtocolError::Correlation);
        }
        if (self.status == Status::Error) != self.error.is_some() {
            return Err(ProtocolError::InvalidEnvelope("error/status"));
        }
        if self.status == Status::Error && self.result.is_some() {
            return Err(ProtocolError::InvalidEnvelope("error/result"));
        }
        self.validate_receipts()
    }
}

impl Response {
    fn validate_receipts(&self) -> Result<()> {
        use mfn_core::v2::ReceiptState;
        for receipt in &self.receipts {
            receipt.validate()?;
        }
        let mutation = matches!(
            self.status,
            Status::Accepted | Status::Pending | Status::Committed
        );
        if mutation && self.receipts.is_empty() {
            return Err(ProtocolError::InvalidEnvelope("missing receipt"));
        }
        if self.status == Status::Committed
            && self
                .receipts
                .iter()
                .any(|r| r.state != ReceiptState::Committed)
        {
            return Err(ProtocolError::InvalidEnvelope("uncommitted receipt"));
        }
        Ok(())
    }
}

fn validate_common(version: u8, request_id: &str) -> Result<()> {
    if version != 2 {
        return Err(ProtocolError::UnsupportedVersion(version));
    }
    validate_request_id(request_id)
}

/// Validate the correlation identifier used by native and coordinator-only requests.
pub fn validate_request_id(request_id: &str) -> Result<()> {
    if request_id.is_empty() || request_id.len() > 128 {
        return Err(ProtocolError::InvalidEnvelope("request_id"));
    }
    if !request_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(ProtocolError::InvalidEnvelope("request_id"));
    }
    Ok(())
}
