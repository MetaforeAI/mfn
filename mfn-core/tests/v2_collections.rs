use mfn_core::v2::payload::Action;
use serde_json::{json, Value};

fn valid(operation: &str, payload: &Value) -> bool {
    Action::decode(operation, payload).is_ok()
}

#[test]
fn excluded_ids_stop_at_two_hundred_fifty_six() {
    let excluded = vec!["7"; 256];
    let mut recall = json!({"query": {"text": "q"}, "session": {"kind": "chat", "id": "c"},
        "exclude_memory_ids": excluded});
    assert!(valid("turn.recall", &recall));
    recall["exclude_memory_ids"]
        .as_array_mut()
        .unwrap()
        .push(json!("1"));
    assert!(!valid("turn.recall", &recall));
}

#[test]
fn tags_and_metadata_enforce_count_and_utf8_byte_limits() {
    let mut put = json!({"memory_id": "1", "content": "x", "tags": vec!["é".repeat(64); 128]});
    assert!(valid("memory.put", &put));
    put["tags"].as_array_mut().unwrap().push(json!("x"));
    assert!(!valid("memory.put", &put));
    put["tags"] = json!(["é".repeat(65)]);
    assert!(!valid("memory.put", &put));
    put["tags"] = json!([]);
    put["metadata"] = json!({"é".repeat(64): "é".repeat(4096)});
    assert!(valid("memory.put", &put));
    put["metadata"] = json!({"é".repeat(65): "x"});
    assert!(!valid("memory.put", &put));
    put["metadata"] = json!({"x": "é".repeat(4097)});
    assert!(!valid("memory.put", &put));
    put["metadata"] = Value::Object((0..128).map(|i| (i.to_string(), json!("v"))).collect());
    assert!(valid("memory.put", &put));
    put["metadata"]["extra"] = json!("v");
    assert!(!valid("memory.put", &put));
}

/// A turn of `memories` memories, each with `subjects` subjects, and `delivered` delivered.
fn turn(memories: usize, subjects: usize, delivered: usize) -> Value {
    let subject = json!({"kind": "entity", "key": "k", "label": "l"});
    let memory = |n: usize| {
        json!({"memory_id": (n + 1).to_string(), "content": "x",
        "subjects": vec![subject.clone(); subjects]})
    };
    let given = json!({"memory_id": "99", "anchor": "1"});
    json!({"turn_id": "0c9a8b7d-6e5f-4a3b-8c2d-1e0f9a8b7c6d", "session": {"kind": "chat", "id": "c"},
        "occurred_at_us": 1, "memories": (0..memories).map(memory).collect::<Vec<_>>(),
        "delivered": vec![given; delivered]})
}

#[test]
fn an_experiences_memories_subjects_and_delivered_lists_are_each_bounded() {
    assert!(valid("turn.ingest", &turn(4, 12, 32)));
    assert!(!valid("turn.ingest", &turn(5, 12, 32)));
    assert!(!valid("turn.ingest", &turn(0, 0, 0)));
    assert!(!valid("turn.ingest", &turn(4, 13, 32)));
    assert!(!valid("turn.ingest", &turn(4, 12, 33)));
}
