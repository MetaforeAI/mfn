use mfn_binary_protocol::v2::{decode_frame, encode_frame, Request};
use mfn_core::v2::Operation;
use serde_json::Value;

#[test]
fn every_operation_fixture_round_trips_and_matches_layer_capabilities() {
    let data: Value = serde_json::from_str(include_str!(
        "../../docs/contracts/v2-operation-fixtures.json"
    ))
    .unwrap();
    for fixture in data["requests"].as_array().unwrap() {
        let request: Request = serde_json::from_value(fixture.clone()).unwrap();
        let now = request
            .operation_id
            .map(|id| id.issued_at_us().unwrap())
            .unwrap_or(0);
        let encoded = encode_frame(&request).unwrap();
        let decoded: Request = decode_frame(&encoded).unwrap();
        assert_eq!(
            serde_json::to_value(&decoded).unwrap(),
            serde_json::to_value(&request).unwrap()
        );
        let operation = Operation::lookup(&request.operation).unwrap();
        for layer in 1..=5 {
            assert_eq!(
                decoded.validate(layer, now).is_ok(),
                operation.layers.contains(&layer)
            );
        }
    }
}

#[test]
fn nested_duplicate_fields_fail_before_typed_validation_or_mutation() {
    let body = br#"{"version":2,"request_id":"ambiguous","operation":"memory.get","pool_id":"default","payload":{"memory_id":"1","memory_id":"2"}}"#;
    let mut frame = (body.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(body);
    assert!(decode_frame::<Request>(&frame).is_err());
}
