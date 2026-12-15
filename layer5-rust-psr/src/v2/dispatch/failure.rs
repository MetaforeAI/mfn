use super::super::{shape::ShapeError, StoreError};
use mfn_binary_protocol::v2::{Response, Status, WireError};
use mfn_persistence::PersistenceError;

pub(super) fn response(request_id: &str, error: anyhow::Error) -> Response {
    let (code, message, retryable) = classify(&error);
    Response {
        version: 2,
        request_id: request_id.into(),
        status: Status::Error,
        result: None,
        error: Some(WireError {
            code: code.into(),
            message: message.into(),
            retryable,
        }),
        receipts: vec![],
    }
}

fn classify(error: &anyhow::Error) -> (&'static str, &'static str, bool) {
    if let Some(error) = error.downcast_ref::<StoreError>() {
        return store_error(error);
    }
    if let Some(error) = error.downcast_ref::<PersistenceError>() {
        return persistence_error(error);
    }
    if error
        .downcast_ref::<mfn_core::v2::ContractError>()
        .is_some()
        || error
            .downcast_ref::<mfn_binary_protocol::v2::ProtocolError>()
            .is_some()
    {
        return ("invalid_request", "Request validation failed", false);
    }
    ("unavailable", "Operation could not be completed", true)
}

fn store_error(error: &StoreError) -> (&'static str, &'static str, bool) {
    match error {
        StoreError::Persistence(error) => persistence_error(error),
        StoreError::PoolNotFound => ("not_found", "Pool not found", false),
        StoreError::Shape(error) => shape_error(*error),
        StoreError::Legacy => ("unavailable", "Stored format is not readable", false),
        StoreError::Conflict => ("conflict", "Immutable pool descriptor conflict", false),
        StoreError::Capacity => ("capacity", "Canonical capacity exhausted", false),
        StoreError::Deadline => ("deadline", "Request deadline exceeded", true),
        _ => ("invalid_request", "Canonical data validation failed", false),
    }
}

fn shape_error(error: ShapeError) -> (&'static str, &'static str, bool) {
    match error {
        ShapeError::Deadline => ("deadline", "Request deadline exceeded", true),
        ShapeError::Budget => ("capacity", "Pool shape budget exhausted", false),
        _ => ("invalid_request", "Shape validation failed", false),
    }
}

fn persistence_error(error: &PersistenceError) -> (&'static str, &'static str, bool) {
    match error {
        PersistenceError::PinCapacity => ("capacity", "Checkpoint lease capacity exhausted", false),
        PersistenceError::Capacity => ("overloaded", "Admission capacity exhausted", true),
        PersistenceError::Conflict => ("conflict", "Operation ID intent conflict", false),
        PersistenceError::BarrierTimeout => ("deadline", "Commit barrier deadline exceeded", true),
        PersistenceError::Deadline => ("deadline", "Admission deadline exceeded", true),
        PersistenceError::Contract(mfn_core::v2::ContractError::PayloadTooLarge) => (
            "payload_too_large",
            "Effect exceeds the journal frame bounds",
            false,
        ),
        PersistenceError::Contract(_) => {
            ("invalid_request", "Operation ID validation failed", false)
        }
        _ => ("unavailable", "Durable writer admission unavailable", true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A journal frame past a bound is refused at admission; the caller is told that,
    /// not that its operation ID is invalid.
    #[test]
    fn an_effect_past_the_journal_frame_bounds_is_named_as_too_large() {
        let too_large = PersistenceError::Contract(mfn_core::v2::ContractError::PayloadTooLarge);
        let (code, _, retryable) =
            classify(&anyhow::Error::new(StoreError::Persistence(too_large)));
        assert_eq!((code, retryable), ("payload_too_large", false));
        let other = PersistenceError::Contract(mfn_core::v2::ContractError::InvalidJson);
        let (code, _, _) = classify(&anyhow::Error::new(StoreError::Persistence(other)));
        assert_eq!(code, "invalid_request");
    }
}
