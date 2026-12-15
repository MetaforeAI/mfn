use mfn_binary_protocol::v2::{decode_frame, encode_frame, Response, Status};
use serde_json::Value;

#[test]
fn shared_response_and_error_fixtures_round_trip_without_lost_fields() {
    let fixtures: Value =
        serde_json::from_str(include_str!("../../docs/contracts/v2-conformance.json")).unwrap();
    for value in fixtures["responses"].as_array().unwrap() {
        let response: Response = serde_json::from_value(value.clone()).unwrap();
        response.validate_for("fixture").unwrap();
        let encoded = encode_frame(&response).unwrap();
        let decoded: Response = decode_frame(&encoded).unwrap();
        decoded.validate_for("fixture").unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), *value);
        assert!(response.validate_for("different-correlation").is_err());
    }
}

#[test]
fn commitment_without_a_matching_receipt_is_never_trusted() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../docs/contracts/v2-conformance.json")).unwrap();
    let mut response: Response = serde_json::from_value(fixture["responses"][1].clone()).unwrap();
    response.status = Status::Committed;
    assert!(response.validate_for("fixture").is_err());
    response.receipts.clear();
    assert!(response.validate_for("fixture").is_err());
}
