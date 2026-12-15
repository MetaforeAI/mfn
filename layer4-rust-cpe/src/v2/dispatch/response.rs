use mfn_binary_protocol::v2::{Request, Response, Status};
use mfn_core::v2::{bounded_json, MAX_FRAME_BYTES};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

pub(super) fn timeout(request: &Request) -> Duration {
    // Budget CPU scheduling before typed validation without allowing an invalid
    // u64 timeout to overflow Instant. Validation still rejects, never rewrites.
    Duration::from_millis(request.timeout_ms.unwrap_or(5_000).clamp(1, 30_000))
}

pub(super) fn ok(request_id: &str, result: Value) -> Response {
    Response {
        version: 2,
        request_id: request_id.into(),
        status: Status::Ok,
        result: Some(result),
        error: None,
        receipts: vec![],
    }
}

pub(super) fn value<T: Serialize>(value: &T) -> anyhow::Result<Value> {
    // Leave room for the response envelope; fail explicitly, never truncate data.
    let bytes = bounded_json(value, MAX_FRAME_BYTES - 1024)
        .map_err(|_| super::StoreError::ResponseTooLarge)?;
    Ok(serde_json::from_slice(&bytes)?)
}
pub(super) fn encode(response: mfn_binary_protocol::v2::Response) -> anyhow::Result<Vec<u8>> {
    use mfn_binary_protocol::v2::{encode_frame, Response, Status, WireError};
    match encode_frame(&response) {
        Ok(bytes) => Ok(bytes),
        Err(_) => Ok(encode_frame(&Response {
            version: 2,
            request_id: response.request_id,
            status: Status::Error,
            result: None,
            receipts: response.receipts,
            error: Some(WireError {
                code: "response_too_large".into(),
                message: "Response exceeds frame limit; narrow the request".into(),
                retryable: false,
            }),
        })?),
    }
}
