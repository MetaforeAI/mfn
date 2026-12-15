use mfn_core::v2::{payload::*, *};
use serde_json::{json, Value};

fn fixtures() -> Vec<Value> {
    let value: Value = serde_json::from_str(include_str!(
        "../../docs/contracts/v2-operation-fixtures.json"
    ))
    .unwrap();
    value["requests"].as_array().unwrap().clone()
}

#[test]
fn every_registered_operation_has_a_typed_fixture_and_rejects_unknown_fields() {
    let fixtures = fixtures();
    assert_eq!(fixtures.len(), operations().len());
    for request in fixtures {
        let operation = request["operation"].as_str().unwrap();
        Operation::lookup(operation).unwrap();
        Action::decode(operation, &request["payload"]).unwrap();
        let mut invalid = request["payload"].clone();
        invalid["unconsumed"] = json!(true);
        assert!(Action::decode(operation, &invalid).is_err(), "{operation}");
    }
}

#[test]
fn invalid_payload_fixtures_cannot_reach_a_layer() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../docs/contracts/v2-invalid-payload-fixtures.json"
    ))
    .unwrap();
    for case in cases {
        let operation = case["operation"].as_str().unwrap();
        assert!(
            Action::decode(operation, &case["payload"]).is_err(),
            "{operation}"
        );
    }
}

#[test]
fn pool_and_memory_fields_are_complete_and_round_trip_as_passive_data() {
    for fixture in fixtures() {
        if fixture["operation"] != "memory.put" {
            continue;
        }
        let data = &fixture["payload"];
        let put: MemoryPut = serde_json::from_value(data.clone()).unwrap();
        put.validate().unwrap();
        let mut expected = data.clone();
        // Coordinates are IEEE f32; validate that conversion explicitly while
        // retaining exact equality for every other canonical field.
        let embedding = put.embedding.as_ref().unwrap();
        expected["embedding"]["values"] = json!(embedding.values);
        let encoded = serde_json::to_value(&put).unwrap();
        assert_eq!(encoded, expected);
        let restored: MemoryPut = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored.embedding.as_ref(), Some(embedding));
    }
    let pool =
        json!({"vector_space": {"id": "caller", "dimensions": 2, "mode": "caller"}, "capacity": 1});
    Action::decode("pool.put", &pool).unwrap();
    let mut invalid = pool;
    invalid["capacity"] = json!(0);
    assert!(Action::decode("pool.put", &invalid).is_err());
}

#[test]
fn missing_vector_descriptor_resolves_to_one_native_default() {
    let pool: PoolPut = serde_json::from_value(json!({"capacity": 100})).unwrap();
    for layer in 1..=5 {
        let space = pool.resolve(layer).unwrap().vector_space;
        assert_eq!(space.id, "caller-patterns");
        assert_eq!(space.dimensions, 256);
        assert_eq!(space.mode, VectorMode::Caller);
    }
    assert!(pool.resolve(6).is_err());
}

#[test]
fn resource_limit_fixture_matches_the_approved_canonical_state_budget() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../docs/contracts/v2-resource-limits.json")).unwrap();
    assert_eq!(
        fixture["canonical_bytes_per_layer"].as_u64().unwrap() as usize,
        MAX_CANONICAL_BYTES
    );
    assert_eq!(MAX_CANONICAL_BYTES, 1024 * 1024 * 1024);
}
