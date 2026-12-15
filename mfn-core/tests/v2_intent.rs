use mfn_core::v2::{
    payload::{layer_intent, Action},
    *,
};
use serde_json::{json, Value};

#[test]
fn canonical_hashes_match_independent_language_fixtures() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../docs/contracts/v2-conformance.json")).unwrap();
    for case in fixture["intents"].as_array().unwrap() {
        assert_eq!(
            hex(&canonical_intent_hash(&case["value"]).unwrap()),
            case["sha256"],
            "{}",
            case["name"]
        );
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn intent(operation: &str, value: Value, layer: u8) -> Value {
    let action = Action::decode_for(operation, &value, layer).unwrap();
    layer_intent(operation, Some("a"), &action, layer).unwrap()
}

#[test]
fn defaults_and_f32_precision_normalize_before_hashing() {
    let implicit = intent(
        "memory.put",
        json!({"memory_id": "1", "content": "x", "embedding": {
        "space_id": "test", "values": [0.1, 1.0]}}),
        1,
    );
    let explicit = intent(
        "memory.put",
        json!({"memory_id": "1", "content": "x", "embedding": {
        "space_id": "test", "values": [0.10000000149011612, 1]},
        "tags": [], "metadata": {}, "retention": {"pinned": false, "expires_at_us": null}}),
        1,
    );
    assert_eq!(implicit, explicit);
    assert_eq!(
        implicit["payload"]["embedding"]["values"][0]
            .as_f64()
            .unwrap(),
        f64::from(0.1_f32)
    );
    assert_eq!(
        canonical_intent_hash(&implicit).unwrap(),
        canonical_intent_hash(&explicit).unwrap()
    );
    let mut changed = implicit.clone();
    changed["pool_id"] = json!("b");
    assert_ne!(
        canonical_intent_hash(&implicit).unwrap(),
        canonical_intent_hash(&changed).unwrap()
    );
}

#[test]
fn native_pool_intent_materializes_one_default_without_rewriting_explicit_spaces() {
    let implicit = intent("pool.put", json!({"capacity": 1}), 2);
    let explicit = intent(
        "pool.put",
        json!({"capacity": 1, "vector_space": {
        "id": "caller-patterns", "mode": "caller", "dimensions": 256}}),
        2,
    );
    assert_eq!(implicit, explicit);
    assert_eq!(intent("pool.put", json!({"capacity": 1}), 5), implicit);
    let custom = json!({"id":"other", "mode":"caller", "dimensions": 2});
    let named = intent(
        "pool.put",
        json!({"capacity": 1, "vector_space": custom}),
        1,
    );
    assert_eq!(named["payload"]["vector_space"], custom);
}

#[test]
fn canonical_bound_depth_array_order_and_numeric_types_are_enforced() {
    assert!(canonical_intent_hash(&json!("x".repeat(MAX_FRAME_BYTES))).is_err());
    let mut deep = Value::Null;
    for _ in 0..34 {
        deep = json!([deep]);
    }
    assert!(canonical_intent_hash(&deep).is_err());
    assert_ne!(
        canonical_intent_hash(&json!([1, 2])).unwrap(),
        canonical_intent_hash(&json!([2, 1])).unwrap()
    );
    assert_ne!(
        canonical_intent_hash(&json!(1)).unwrap(),
        canonical_intent_hash(&json!(1.0)).unwrap()
    );
    assert_ne!(
        canonical_intent_hash(&json!(0.0)).unwrap(),
        canonical_intent_hash(&json!(-0.0)).unwrap()
    );
}
