use mfn_core::v2::{ExpiryCandidate, OperatorResolution};
use serde_json::Value;

fn fixtures() -> Value {
    serde_json::from_str(include_str!("../../docs/contracts/v2-record-fixtures.json")).unwrap()
}

#[test]
fn expiry_and_operator_fixtures_require_original_owner_identity_and_window() {
    let fixtures = fixtures();
    for value in fixtures["expiry_candidates"].as_array().unwrap() {
        let candidate: ExpiryCandidate = serde_json::from_value(value.clone()).unwrap();
        candidate.validate().unwrap();
        assert_eq!(serde_json::to_value(candidate).unwrap(), *value);
    }
    for value in fixtures["operator_resolutions"].as_array().unwrap() {
        let resolution: OperatorResolution = serde_json::from_value(value.clone()).unwrap();
        let issued = resolution.resolution_id.issued_at_us().unwrap();
        resolution.validate_at(issued).unwrap();
        assert!(resolution.validate_at(issued + 604_800_000_001).is_err());
        assert_eq!(serde_json::to_value(resolution).unwrap(), *value);
    }
}
