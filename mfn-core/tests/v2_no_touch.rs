use mfn_core::v2::{payload::*, Operation};
use serde_json::json;

#[test]
fn peek_is_a_nonmutating_layer_one_read_by_memory_id() {
    let payload = json!({"memory_id": "18446744073709551615"});
    for layer in 1..=5 {
        let peek = Action::decode_for("memory.peek", &payload, layer);
        assert_eq!(peek.is_ok(), layer == 1, "layer {layer}");
    }
    let action = Action::decode("memory.peek", &payload).unwrap();
    assert!(matches!(action, Action::MemoryPeek(_)));
    assert_eq!(action.operation(), "memory.peek");
    let intent = layer_intent("memory.peek", Some("pool"), &action, 1).unwrap();
    assert!(layer_intent("memory.peek", Some("pool"), &action, 2).is_err());
    assert_eq!(intent["payload"], payload);
    assert!(!Operation::lookup("memory.peek").unwrap().mutation);
    for invalid in [
        json!({}),
        json!({"memory_id": "0"}),
        json!({"memory_id": 1}),
    ] {
        assert!(Action::decode("memory.peek", &invalid).is_err());
    }
}
