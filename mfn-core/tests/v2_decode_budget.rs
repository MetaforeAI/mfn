use mfn_core::v2::strict_json;
use serde_json::{json, Value};

#[test]
fn raw_collections_are_bounded_before_a_typed_action_is_constructed() {
    let array = format!("[{}]", vec!["0"; 8192].join(","));
    assert!(strict_json::<Value>(array.as_bytes()).is_ok());
    let array = format!("[{},0]", vec!["0"; 8192].join(","));
    assert!(strict_json::<Value>(array.as_bytes()).is_err());
    let object = (0..128).map(|i| (i.to_string(), json!(0))).collect();
    let mut object = Value::Object(object);
    assert!(strict_json::<Value>(&serde_json::to_vec(&object).unwrap()).is_ok());
    object["extra"] = json!(0);
    assert!(strict_json::<Value>(&serde_json::to_vec(&object).unwrap()).is_err());
}

#[test]
fn small_json_cannot_expand_to_unbounded_parser_bookkeeping() {
    let branch = format!("[{}]", vec!["0"; 8192].join(","));
    let tree = format!("[{}]", vec![branch; 9].join(","));
    assert!(tree.len() < 200_000);
    assert!(strict_json::<Value>(tree.as_bytes()).is_err());
}

#[test]
fn largest_allowed_memory_collections_remain_decodable() {
    let fixtures: Value = serde_json::from_str(include_str!(
        "../../docs/contracts/v2-operation-fixtures.json"
    ))
    .unwrap();
    let mut request = fixtures["requests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["operation"] == "memory.put")
        .unwrap()
        .clone();
    request["payload"]["tags"] = json!(vec!["t"; 128]);
    request["payload"]["metadata"] = Value::Object(
        (0..128)
            .map(|i| (i.to_string(), json!("v".repeat(4096))))
            .collect(),
    );
    request["payload"]["embedding"] = json!({"space_id": "max", "values": vec![1.0; 8192]});
    let bytes = serde_json::to_vec(&request).unwrap();
    let parsed = strict_json::<Value>(&bytes).unwrap();
    mfn_core::v2::payload::Action::decode("memory.put", &parsed["payload"]).unwrap();
}
