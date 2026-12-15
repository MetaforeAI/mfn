//! `internal.mapping.reset`: one pool's learned state discarded online, as
//! a journalled, idempotent mutation; other pools untouched; replayed after
//! a reopen; missing pools and conflicting reuse of an operation ID are refused.
use super::{event, learn_of, request, Engine, DIMENSIONS, VARIANTS};
use crate::v2::tests::directory;
use mfn_binary_protocol::v2::{Request, Status};
use mfn_core::v2::DsrMapping;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const RESET: &str = "internal.mapping.reset";

fn reset(pool: &str) -> Request {
    request(RESET, Some(pool), json!({}))
}

fn learn(pool: &str, index: usize) -> Request {
    request(
        "internal.mapping.learn",
        Some(pool),
        learn_of(&[event(index)]),
    )
}

impl Engine {
    async fn caller_pool(&self, pool: &str) {
        let space = json!({"id": "map-space", "dimensions": DIMENSIONS, "mode": "caller"});
        let payload = json!({"capacity": 8, "vector_space": space});
        let created = self.send(request("pool.put", Some(pool), payload)).await;
        assert_eq!(created.status, Status::Committed, "{:?}", created.error);
    }

    fn digest(&self, pool: &str) -> Option<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        self.store.mapping_digest_until(pool, deadline).unwrap()
    }

    async fn committed(&self, request: Request) -> Vec<mfn_core::v2::Receipt> {
        let response = self.send(request).await;
        assert_eq!(response.status, Status::Committed, "{:?}", response.error);
        let result = response.result.unwrap();
        assert_eq!(result["operation"], RESET);
        response.receipts
    }
}

/// Pool "a"'s own part of a fingerprint: its saved mapping and readouts.
fn pool_a(fingerprint: Value) -> Value {
    json!({"digest": fingerprint["digest"], "activations": fingerprint["activations"]})
}

/// What pool "a" gives after learns 0..9 from nothing.
async fn fresh(mapping: DsrMapping) -> Value {
    let root = directory();
    let engine = Engine::fixture(root.path(), mapping).await;
    engine.learn(0..9).await;
    let fingerprint = pool_a(engine.fingerprint().await);
    engine.stop();
    fingerprint
}

#[tokio::test]
async fn a_reset_discards_one_pool_once_and_replays() {
    for mapping in VARIANTS {
        let root = directory();
        let engine = Engine::fixture(root.path(), mapping).await;
        engine.caller_pool("b").await;
        engine.learn(0..5).await;
        assert_eq!(engine.send(learn("b", 3)).await.status, Status::Committed);
        let kept = engine.digest("b");
        let request = reset("a");
        let receipts = engine.committed(request.clone()).await;
        assert_eq!(
            engine.committed(request.clone()).await,
            receipts,
            "applied once"
        );
        let section = engine.stats().await["mapping"].clone();
        assert_eq!(
            (section["mappings"].as_u64(), section["discarded"].as_u64()),
            (Some(1), Some(1))
        );
        assert_eq!(
            (engine.digest("a"), engine.digest("b")),
            (None, kept.clone())
        );
        let probe = super::vectors(1, 3).remove(0);
        let read = engine.activate("a", &probe, &[]).await.result.unwrap();
        assert_eq!(read["learned"], false);
        engine.stop();
        let reopened = Engine::open(root.path(), mapping);
        assert_eq!(
            reopened.committed(request).await,
            receipts,
            "retried after reopen"
        );
        assert_eq!((reopened.digest("a"), reopened.digest("b")), (None, kept));
        reopened.learn(0..5).await;
        reopened.checkpoint_now().await;
        reopened.learn(5..9).await;
        let live = pool_a(reopened.fingerprint().await);
        reopened.stop();
        let again = Engine::open(root.path(), mapping);
        assert_eq!(pool_a(again.fingerprint().await), live, "checkpoint + tail");
        again.stop();
        assert_eq!(
            live,
            fresh(mapping).await,
            "{mapping:?}: learns again from nothing"
        );
    }
}

#[tokio::test]
async fn reset_commits_once_for_an_empty_pool_and_refuses_invalid_requests() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    let empty = reset("wide");
    let receipts = engine.committed(empty.clone()).await;
    assert_eq!(receipts.len(), 1);
    assert_eq!(engine.committed(empty).await, receipts);
    assert_eq!(engine.digest("wide"), None);
    assert_eq!(
        engine.send(reset("zz")).await.error.unwrap().code,
        "not_found"
    );
    let unknown = engine
        .send(request(RESET, Some("a"), json!({"rows": 1})))
        .await;
    assert_eq!(unknown.error.unwrap().code, "invalid_request");
    let first = reset("a");
    engine.committed(first.clone()).await;
    let mut other = learn("a", 0);
    other.operation_id = first.operation_id;
    let conflict = engine.send(other).await.error.unwrap();
    assert_eq!(
        (conflict.code.as_str(), conflict.retryable),
        ("conflict", false)
    );
    let health = engine.send(request("health.get", None, json!({}))).await;
    let internal = health.result.unwrap()["internal_capabilities"].clone();
    assert!(internal.as_array().unwrap().contains(&json!(RESET)));
    engine.stop();
}
