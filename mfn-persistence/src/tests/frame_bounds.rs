//! Every journal frame the writer admits is a frame recovery reads back. A frame
//! past the strict reader's bounds (bytes, array elements, object entries, depth,
//! nodes) is refused at admission with `PayloadTooLarge`, changes nothing, and the
//! store keeps opening.
use super::{open, stop, submit, tempdir};
use crate::{frame::Record, Event, Journal, JournalConfig, PersistenceError};
use mfn_core::v2::{
    ContractError, OperationId, Receipt, ReceiptState, MAX_FRAME_BYTES, MAX_JSON_ARRAY,
    MAX_JSON_DEPTH, MAX_JSON_NODES, MAX_JSON_OBJECT, MAX_VECTOR_DIMENSION,
};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

/// Nodes as the strict reader counts them: every value one, keys none.
fn count(value: &Value) -> usize {
    1 + match value {
        Value::Array(items) => items.iter().map(count).sum(),
        Value::Object(map) => map.values().map(count).sum(),
        _ => 0,
    }
}

/// Nodes of an event frame other than its payload's.
fn overhead() -> usize {
    let receipt = Receipt {
        store_generation: uuid::Uuid::new_v4(),
        writer_epoch: uuid::Uuid::new_v4(),
        sequence: 1,
        operation_id: OperationId::new(),
        state: ReceiptState::Accepted,
    };
    let event = Event {
        receipt,
        intent_hash: [0; 32],
        payload: json!({}),
    };
    count(&serde_json::to_value(Record::Event(event)).unwrap()) - 1
}

/// A payload whose event frame holds exactly `total` nodes.
fn nodes(total: usize) -> Value {
    let content = total - overhead() - 2;
    let full = (content - 1) / (MAX_JSON_ARRAY + 1);
    let rest = content - 1 - full * (MAX_JSON_ARRAY + 1);
    let mut rows = vec![json!(vec![0; MAX_JSON_ARRAY]); full];
    rows.push(json!(vec![0; rest]));
    let payload = json!({ "rows": rows });
    assert_eq!(count(&payload) + overhead(), total);
    payload
}

/// A payload whose frame nests arrays and objects exactly `depth` deep (the
/// frame and the payload are the outer two).
fn depth(depth: u32) -> Value {
    let inner = (3..depth).fold(json!([]), |inner, _| json!([inner]));
    json!({ "nest": inner })
}

fn array(length: usize) -> Value {
    json!({ "list": vec![7; length] })
}

fn object(entries: usize) -> Value {
    let map = (0..entries).map(|i| (format!("k{i}"), json!(i))).collect();
    json!({ "map": Value::Object(map) })
}

fn text(bytes: usize) -> Value {
    json!({ "text": "x".repeat(bytes) })
}

/// Each bound with the largest payload inside it and one past it.
fn bounds() -> Vec<(&'static str, Value, Value)> {
    vec![
        ("array", array(MAX_JSON_ARRAY), array(MAX_JSON_ARRAY + 1)),
        (
            "object",
            object(MAX_JSON_OBJECT),
            object(MAX_JSON_OBJECT + 1),
        ),
        ("depth", depth(MAX_JSON_DEPTH), depth(MAX_JSON_DEPTH + 1)),
        ("nodes", nodes(MAX_JSON_NODES), nodes(MAX_JSON_NODES + 1)),
        ("bytes", text(MAX_FRAME_BYTES - 4096), text(MAX_FRAME_BYTES)),
    ]
}

fn reopen(path: &Path) -> Vec<Value> {
    let mut payloads = Vec::new();
    let (mut journal, report) = Journal::open(path, JournalConfig::default(), |event| {
        payloads.push(event.payload.clone());
        Ok(())
    })
    .unwrap_or_else(|error| panic!("the store does not reopen: {error:?}"));
    assert_eq!(report.events_replayed, payloads.len());
    stop(&mut journal);
    payloads
}

async fn committed(journal: &Journal, receipt: &Receipt) {
    let receipt = journal
        .await_commit(receipt, Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(receipt.state, ReceiptState::Committed);
}

#[tokio::test]
async fn each_bound_is_admitted_inside_refused_past_and_the_store_reopens() {
    for (bound, inside, past) in bounds() {
        let directory = tempdir();
        let mut journal = open(directory.path());
        let intent = json!({ "bound": bound });
        let receipt = journal
            .admit(OperationId::new(), &intent, inside.clone(), |_| {})
            .unwrap_or_else(|error| panic!("{bound}: inside refused: {error:?}"));
        committed(&journal, &receipt).await;
        let mut applied = false;
        let refused = journal.admit(OperationId::new(), &intent, past, |_| applied = true);
        assert!(
            matches!(
                refused,
                Err(PersistenceError::Contract(ContractError::PayloadTooLarge))
            ),
            "{bound}: {refused:?}"
        );
        assert!(!applied, "{bound}: a refused admission applied");
        let after = submit(&journal, "after");
        committed(&journal, &after).await;
        stop(&mut journal);
        drop(journal);
        let payloads = reopen(directory.path());
        assert_eq!(payloads.len(), 2, "{bound}");
        assert!(payloads[0] == inside, "{bound}: the admitted frame changed");
        assert_eq!(payloads[1]["key"], "after", "{bound}");
    }
}

#[tokio::test]
async fn the_largest_embedding_a_pool_may_have_is_journalled_and_read_back_bit_for_bit() {
    let directory = tempdir();
    let mut journal = open(directory.path());
    let values: Vec<f32> = (0..MAX_VECTOR_DIMENSION)
        .map(|i| (i as f32 * 0.618_034).cos() / 90.5)
        .collect();
    let payload = json!({ "embedding": { "space_id": "max", "values": values } });
    let receipt = journal
        .admit(OperationId::new(), &json!({ "put": 1 }), payload, |_| {})
        .unwrap();
    committed(&journal, &receipt).await;
    stop(&mut journal);
    drop(journal);
    let payloads = reopen(directory.path());
    let read: Vec<f32> =
        serde_json::from_value(payloads[0]["embedding"]["values"].clone()).unwrap();
    let bits = |values: &[f32]| values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&read), bits(&values));
}
