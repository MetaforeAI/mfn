//! Refusals: wrong-width vectors and missing pools are rejected; malformed
//! requests change nothing; a store opened with another variant than the
//! one that wrote its mapping refuses to open.
use super::{event, learn_of, learn_request, request, vectors, Engine, DIMENSIONS, VARIANTS};
use crate::v2::{tests::directory, DsrStore, StoreConfig, StoreError};
use mfn_binary_protocol::v2::{Response, Status};
use mfn_core::v2::DsrMapping;
use serde_json::{json, Value};
use std::time::Duration;

const OPERATIONS: [&str; 4] = [
    "internal.mapping.learn",
    "internal.mapping.activate",
    "internal.mapping.reset",
    "internal.mapping.warm",
];

fn refused(response: &Response, code: &str) {
    assert_eq!(response.status, Status::Error);
    let error = response.error.as_ref().unwrap();
    assert_eq!(error.code, code, "{}", error.message);
    assert!(!error.retryable, "{code} is not retryable");
    assert!(response.receipts.is_empty(), "nothing admitted");
}

#[tokio::test]
async fn health_lists_exactly_the_mapping_operations_as_internal_never_public() {
    for mapping in VARIANTS {
        let root = directory();
        let engine = Engine::fixture(root.path(), mapping).await;
        let health = engine.send(request("health.get", None, json!({}))).await;
        let result = health.result.unwrap();
        assert_eq!(result["internal_capabilities"], json!(OPERATIONS));
        let public = result["capabilities"].as_array().unwrap();
        for operation in OPERATIONS {
            assert!(!public.contains(&json!(operation)), "never public");
        }
        engine.stop();
    }
}

#[tokio::test]
async fn learning_and_activation_refuse_the_wrong_width_or_a_missing_pool() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    let probe = vectors(1, 4).remove(0);
    for (pool, code) in [("wide", "invalid_request"), ("zz", "not_found")] {
        let learn = request("internal.mapping.learn", Some(pool), learn_of(&[event(0)]));
        refused(&engine.send(learn).await, code);
        refused(&engine.activate(pool, &probe, &[]).await, code);
    }
    assert_eq!(engine.stats().await["mapping"]["mappings"], 0);
    engine.stop();
}

#[tokio::test]
async fn malformed_learns_change_nothing() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Sparse).await;
    let unit = vectors(1, 5).remove(0);
    let short = vec![0.5f32; DIMENSIONS - 1];
    let mut huge: Vec<f64> = unit.iter().map(|&value| f64::from(value)).collect();
    huge[0] = 1e39;
    let many: Vec<_> = (0..65).map(|_| unit.clone()).collect();
    let events = [
        json!({"input": short}),
        json!({"input": unit, "context": [short]}),
        json!({"input": unit, "used": [huge]}),
        json!({"input": vec![0.0f32; DIMENSIONS]}),
        json!({"input": unit, "context": many}),
        json!({"input": unit, "memory_id": "1"}),
        json!({"context": [unit]}),
    ];
    let valid = json!({"input": unit});
    let mut payloads: Vec<Value> = events
        .into_iter()
        .map(|bad| learn_of(&[valid.clone(), bad]))
        .collect();
    payloads.push(valid.clone());
    payloads.push(learn_of(&[]));
    payloads.push(learn_of(&vec![valid.clone(); 9]));
    payloads.push(json!({"events": [valid], "memory_id": "1"}));
    for payload in payloads {
        let response = engine
            .send(request("internal.mapping.learn", Some("a"), payload))
            .await;
        refused(&response, "invalid_request");
    }
    let mut unidentified = learn_request(0);
    unidentified.operation_id = None;
    refused(&engine.send(unidentified).await, "invalid_request");
    assert_eq!(engine.stats().await["mapping"]["mappings"], 0);
    let response = engine.activate("a", &short, &[]).await;
    refused(&response, "invalid_request");
    engine.stop();
}

fn open(root: &std::path::Path, mapping: DsrMapping) -> crate::v2::Result<DsrStore> {
    let config = StoreConfig {
        mapping,
        ..StoreConfig::default()
    };
    DsrStore::open(root, config).map(|(store, _)| store)
}

fn refuses_to_open(root: &std::path::Path, mapping: DsrMapping) {
    let error = open(root, mapping)
        .err()
        .expect("another variant must not open");
    assert!(matches!(error, StoreError::MappingRefused(_)), "{error:?}");
}

#[tokio::test]
async fn a_store_refuses_to_open_with_another_variant_from_checkpoint_or_tail() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    engine.learn(0..3).await;
    engine.stop();
    refuses_to_open(root.path(), DsrMapping::Sparse);
    let mut store = open(root.path(), DsrMapping::Grown).unwrap();
    store.pause_writes().unwrap();
    store.checkpoint().unwrap();
    store.shutdown(Duration::from_secs(5)).unwrap();
    refuses_to_open(root.path(), DsrMapping::Sparse);
    let reopened = Engine::open(root.path(), DsrMapping::Grown);
    assert_eq!(reopened.stats().await["mapping"]["events"], 3);
    reopened.stop();
}

/// A sparse pool's first learn journals every row; above about 3,200
/// dimensions that effect cannot fit one journal frame and the learn is
/// refused with `capacity` before admission, leaving no mapping.
#[tokio::test]
async fn a_learn_whose_rows_cannot_fit_a_frame_is_refused_before_admission() {
    let root = directory();
    let engine = Engine::open(root.path(), DsrMapping::Sparse);
    let space = json!({"id": "wide", "dimensions": 4096, "mode": "caller"});
    let payload = json!({"capacity": 4, "vector_space": space});
    let created = engine.send(request("pool.put", Some("w"), payload)).await;
    assert_eq!(created.status, Status::Committed);
    let before = engine.store.flush(Duration::from_secs(5)).await.unwrap();
    let input = vec![1.0f32 / 64.0; 4096];
    let learn = request(
        "internal.mapping.learn",
        Some("w"),
        learn_of(&[json!({"input": input})]),
    );
    refused(&engine.send(learn).await, "capacity");
    let after = engine.store.flush(Duration::from_secs(5)).await.unwrap();
    assert_eq!(after.sequence, before.sequence, "nothing journalled");
    assert_eq!(engine.stats().await["mapping"]["mappings"], 0);
    engine.stop();
}

#[tokio::test]
async fn retired_code_and_direction_operations_are_refused() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    let probe = vectors(1, 12).remove(0);
    let before = engine.store.flush(Duration::from_secs(5)).await.unwrap();
    let retired = [
        ("internal.mapping.code", json!({"inputs": [probe]})),
        ("internal.mapping.direction", json!({"units": [0]})),
    ];
    for (op, payload) in retired {
        let mut req = request(op, Some("a"), payload);
        req.operation_id = None;
        req.durability = None;
        refused(&engine.send(req).await, "invalid_request");
    }
    let after = engine.store.flush(Duration::from_secs(5)).await.unwrap();
    assert_eq!(after.sequence, before.sequence, "nothing journalled");
    engine.stop();
}

#[tokio::test]
async fn malformed_warm_requests_are_refused_and_change_nothing() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    let unit = vectors(1, 13).remove(0);
    let short = vec![0.5f32; DIMENSIONS - 1];
    let too_many: Vec<_> = (0..257).map(|_| unit.clone()).collect();
    for payload in [
        json!({"embeddings": too_many}),
        json!({"embeddings": [short]}),
        json!({"embeddings": [vec![0.0f32; DIMENSIONS]]}),
        json!({"embeddings": [unit.clone()], "extra": true}),
    ] {
        let req = request("internal.mapping.warm", Some("a"), payload);
        refused(&engine.send(req).await, "invalid_request");
    }
    let mut with_op = request(
        "internal.mapping.warm",
        Some("a"),
        json!({"embeddings": [unit]}),
    );
    with_op.operation_id = Some(mfn_core::v2::OperationId::new());
    refused(&engine.send(with_op).await, "invalid_request");
    assert_eq!(engine.stats().await["mapping"]["mappings"], 0);
    engine.stop();
}
