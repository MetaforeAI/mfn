use mfn_binary_protocol::v2::*;
use mfn_core::v2::{OperationId, Receipt, ReceiptState};
use serde_json::{json, Value};

fn ping() -> Request {
    Request {
        version: 2,
        request_id: "test-ping".into(),
        operation: "ping".into(),
        pool_id: None,
        payload: json!({}),
        timeout_ms: None,
        operation_id: None,
        durability: None,
    }
}

#[test]
fn version_scope_fields_and_capabilities_are_validated() {
    let now = mfn_core::current_timestamp();
    ping().validate(5, now).unwrap();
    let mut request = ping();
    request.version = 1;
    assert!(matches!(
        request.validate(5, now),
        Err(ProtocolError::UnsupportedVersion(1))
    ));
    request = ping();
    request.request_id = "unsafe\nlog".into();
    assert!(request.validate(5, now).is_err());
    request = ping();
    request.pool_id = Some("default".into());
    assert!(request.validate(5, now).is_err());
    request = ping();
    request.operation = "unknown".into();
    assert!(request.validate(5, now).is_err());
    request = ping();
    request.timeout_ms = Some(0);
    assert!(request.validate(5, now).is_err());
    request = ping();
    request.payload = json!([]);
    assert!(request.validate(5, now).is_err());
}

#[test]
fn mutation_requires_pool_and_fresh_operation_id() {
    let mut request = ping();
    request.operation = "memory.put".into();
    let now = mfn_core::current_timestamp();
    assert!(request.validate(1, now).is_err());
    request.pool_id = Some("default".into());
    assert!(request.validate(1, now).is_err());
    request.operation_id = Some(OperationId::new());
    request.payload = json!({"memory_id": "1", "content": "test memory"});
    request.validate(1, now).unwrap();
    assert!(request.validate(5, now).is_err());
    assert!(request
        .validate(1, now + mfn_core::v2::OPERATION_WINDOW_US + 1_000_000)
        .is_err());
}

#[test]
fn unknown_and_duplicate_top_level_fields_are_rejected() {
    let mut value = serde_json::to_value(ping()).unwrap();
    value["unsupported"] = json!(true);
    assert!(serde_json::from_value::<Request>(value).is_err());
    let duplicate =
        r#"{"version":2,"version":1,"request_id":"ping","operation":"ping","payload":{}}"#;
    assert!(serde_json::from_str::<Request>(duplicate).is_err());
}

#[test]
fn responses_cannot_hide_error_or_forge_correlation_or_commitment() {
    let mut response = Response {
        version: 2,
        request_id: "ping".into(),
        status: Status::Ok,
        result: Some(json!({})),
        error: None,
        receipts: vec![],
    };
    response.validate_for("ping").unwrap();
    assert!(matches!(
        response.validate_for("other"),
        Err(ProtocolError::Correlation)
    ));
    response.status = Status::Error;
    assert!(response.validate_for("ping").is_err());
    response.status = Status::Committed;
    assert!(response.validate_for("ping").is_err());
    response.receipts.push(Receipt {
        store_generation: uuid_from("550e8400-e29b-41d4-a716-446655440000"),
        writer_epoch: uuid_from("550e8400-e29b-41d4-a716-446655440001"),
        operation_id: OperationId::new(),
        sequence: 1,
        state: ReceiptState::Accepted,
    });
    assert!(response.validate_for("ping").is_err());
    response.receipts[0].state = ReceiptState::Committed;
    response.validate_for("ping").unwrap();
}

fn uuid_from(text: &str) -> uuid::Uuid {
    text.parse().unwrap()
}

#[test]
fn json_error_messages_do_not_echo_private_payloads() {
    let error = serde_json::from_str::<Value>("SECRET-CONTENT").unwrap_err();
    assert_eq!(
        ProtocolError::Json(error).to_string(),
        "invalid JSON payload"
    );
}

#[test]
fn invalid_receipt_identity_is_rejected_even_when_marked_committed() {
    let mut response = Response {
        version: 2,
        request_id: "identity".into(),
        status: Status::Committed,
        result: Some(json!({})),
        error: None,
        receipts: vec![Receipt {
            store_generation: uuid::Uuid::nil(),
            writer_epoch: uuid::Uuid::new_v4(),
            operation_id: OperationId::new(),
            sequence: 1,
            state: ReceiptState::Committed,
        }],
    };
    assert!(response.validate_for("identity").is_err());
    response.receipts[0].store_generation = uuid::Uuid::new_v4();
    response.receipts[0].sequence = 0;
    assert!(response.validate_for("identity").is_err());
}
