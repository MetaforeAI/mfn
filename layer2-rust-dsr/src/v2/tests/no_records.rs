//! Layer 2 keeps no record: every memory operation is refused before
//! anything is written, and after driving the real store through every
//! operation it serves (and every one it refuses) no journal event or
//! checkpoint row holds a record, a memory id or a memory's content.
use super::directory;
use super::mapping::{event, learn_of, request, vectors, Engine, VARIANTS};
use mfn_binary_protocol::v2::{Request, Status};
use mfn_core::v2::{Durability, Operation, OperationId};
use mfn_persistence::{checkpoint::Restore, Journal, JournalConfig};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

const CONTENT: &str = "unmistakable record content 7f3a";
const MEMORY_ID: &str = "4242424242";

/// Every memory operation a caller could send, public and private.
fn memory_requests() -> Vec<Request> {
    let embedding = json!({"space_id": "map-space", "values": vectors(1, 1)[0]});
    let put = json!({"memory_id": MEMORY_ID, "content": CONTENT, "embedding": embedding,
        "tags": ["kept"], "metadata": {"owner": "test"}});
    let reference = json!({"memory_id": MEMORY_ID});
    let operations = [
        ("memory.put", put),
        ("memory.get", reference.clone()),
        ("memory.peek", reference.clone()),
        ("memory.delete", reference.clone()),
        ("memory.search", json!({"query": CONTENT})),
        ("memory.list", json!({})),
        ("internal.memory.inspect", reference.clone()),
        ("internal.memory.expire", json!({"candidate": reference})),
        ("internal.memory.search", json!({"query": CONTENT})),
        ("internal.memory.nearest", json!({"embedding": embedding})),
    ];
    operations
        .into_iter()
        .map(|(operation, payload)| {
            let mutation = Operation::lookup(operation).is_ok_and(|found| found.mutation)
                || operation == "internal.memory.expire";
            Request {
                version: 2,
                request_id: "no-records".into(),
                operation: operation.into(),
                pool_id: Some("a".into()),
                payload,
                timeout_ms: Some(5_000),
                operation_id: mutation.then(OperationId::new),
                durability: mutation.then_some(Durability::Committed),
            }
        })
        .collect()
}

#[tokio::test]
async fn every_memory_operation_is_refused_and_nothing_is_written() {
    let root = directory();
    let engine = Engine::fixture(root.path(), VARIANTS[0]).await;
    let before = engine.store.flush(Duration::from_secs(5)).await.unwrap();
    for refused in memory_requests() {
        let operation = refused.operation.clone();
        let response = engine.send(refused).await;
        assert_eq!(response.status, Status::Error, "{operation}");
        assert_eq!(
            response.error.unwrap().code,
            "invalid_request",
            "{operation}"
        );
        assert!(response.receipts.is_empty(), "{operation}");
    }
    let after = engine.store.flush(Duration::from_secs(5)).await.unwrap();
    assert_eq!(after.sequence, before.sequence, "nothing journalled");
    let health = engine.send(request("health.get", None, json!({}))).await;
    let result = health.result.unwrap();
    let served = [
        result["capabilities"].clone(),
        result["internal_capabilities"].clone(),
    ];
    for list in served {
        for name in list.as_array().unwrap() {
            assert!(!name.as_str().unwrap().contains("memory"), "{name}");
        }
    }
    let stats = engine.stats().await;
    assert!(stats.get("records").is_none(), "{stats}");
    assert!(stats.get("telemetry").is_none(), "{stats}");
    engine.stop();
}

/// Every operation layer 2 serves, and every memory operation it refuses,
/// with a checkpoint in the middle and a journal tail after it.
async fn drive(root: &Path, mapping: mfn_core::v2::DsrMapping) {
    let engine = Engine::fixture(root, mapping).await;
    for refused in memory_requests() {
        engine.send(refused).await;
    }
    engine.learn(0..6).await;
    let probe = vectors(2, 7);
    engine.activate("a", &probe[0], &probe[1..]).await;
    let warm = request(
        "internal.mapping.warm",
        Some("a"),
        json!({"embeddings": probe}),
    );
    assert_eq!(engine.send(warm).await.status, Status::Ok);
    engine.checkpoint_now().await;
    let reset = request("internal.mapping.reset", Some("a"), json!({}));
    assert_eq!(engine.send(reset).await.status, Status::Committed);
    let learn = request("internal.mapping.learn", Some("a"), learn_of(&[event(9)]));
    assert_eq!(engine.send(learn).await.status, Status::Committed);
    let gone = request("pool.delete", Some("h"), json!({}));
    assert_eq!(engine.send(gone).await.status, Status::Committed);
    engine.stop();
}

/// The kind of every journal event and the first byte of every
/// checkpoint key, read back through the journal itself.
fn stored(root: &Path) -> (Vec<Value>, Vec<u8>) {
    let config = JournalConfig {
        owner: "layer2".into(),
        ..Default::default()
    };
    let (mut kinds, mut prefixes) = (Vec::new(), Vec::new());
    let (mut journal, _) = Journal::open_state(root, config, |item| {
        match item {
            Restore::Event(event) => kinds.push(event.payload["kind"].clone()),
            Restore::Canonical { key, .. } => prefixes.push(key[0]),
        }
        Ok(())
    })
    .unwrap();
    journal.shutdown(Duration::from_secs(5)).unwrap();
    (kinds, prefixes)
}

/// Every byte of every file under `root`.
fn every_file(root: &Path, found: &mut Vec<Vec<u8>>) {
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            every_file(&path, found);
        } else {
            found.push(std::fs::read(&path).unwrap());
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[tokio::test]
async fn the_journal_and_checkpoint_never_hold_a_record() {
    for mapping in VARIANTS {
        let root = directory();
        drive(root.path(), mapping).await;
        let (kinds, prefixes) = stored(root.path());
        let allowed = [
            "pool_put",
            "pool_delete",
            "mapping_learn",
            "mapping_discard",
        ];
        assert!(!kinds.is_empty(), "a journal tail after the checkpoint");
        assert!(kinds
            .iter()
            .all(|kind| allowed.contains(&kind.as_str().unwrap())));
        assert!(!prefixes.is_empty(), "a checkpoint was restored");
        assert!(
            prefixes.iter().all(|prefix| [0, 4, 5].contains(prefix)),
            "{prefixes:?}"
        );
        let mut files = Vec::new();
        every_file(root.path(), &mut files);
        assert!(files.len() > 2, "journal and checkpoint files");
        let markers: [&[u8]; 5] = [
            CONTENT.as_bytes(),
            MEMORY_ID.as_bytes(),
            b"memory_id",
            b"memory_put",
            b"\"content\"",
        ];
        for bytes in &files {
            for marker in markers {
                assert!(
                    !contains(bytes, marker),
                    "{}",
                    String::from_utf8_lossy(marker)
                );
            }
        }
    }
}
