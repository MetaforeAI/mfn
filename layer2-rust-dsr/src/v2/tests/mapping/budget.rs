//! The mapping is charged to the store's budget and reported by
//! `stats.get`; deleting the pool removes it, live and after a reopen.
use super::{request, vectors, Engine, DIMENSIONS, UNITS_AFTER, VARIANTS};
use crate::v2::tests::directory;
use mfn_binary_protocol::v2::Status;
use mfn_core::v2::DsrMapping;
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn the_mapping_is_charged_and_reported() {
    for mapping in VARIANTS {
        let root = directory();
        let engine = Engine::fixture(root.path(), mapping).await;
        let empty = engine.stats().await;
        assert_eq!(empty["mapping"]["mappings"], 0);
        assert_eq!(empty["mapping"]["bytes"], 0);
        let charged = engine.store.stats().charged_bytes;
        engine.learn(0..UNITS_AFTER).await;
        let stats = engine.stats().await;
        let section = &stats["mapping"];
        let name = if mapping == DsrMapping::Grown {
            "grown"
        } else {
            "sparse"
        };
        assert_eq!(section["variant"], name);
        assert_eq!(
            (section["mappings"].as_u64(), section["events"].as_u64()),
            (Some(1), Some(UNITS_AFTER as u64))
        );
        let bytes = section["bytes"].as_u64().unwrap() as usize;
        assert!(bytes > DIMENSIONS * 4, "{bytes}");
        assert!(section["units"].as_u64().unwrap() > 0);
        let growth = engine.store.stats().charged_bytes - charged;
        assert_eq!(growth, bytes, "charged exactly as reported");
        engine.stop();
    }
}

#[tokio::test]
async fn deleting_the_pool_removes_its_mapping_live_and_after_reopen() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    engine.learn(0..3).await;
    engine.store.flush(Duration::from_secs(5)).await.unwrap();
    engine.store.pause_writes().unwrap();
    engine.store.checkpoint().unwrap();
    engine.store.resume_writes().unwrap();
    let charged = engine.store.stats().charged_bytes;
    let delete = engine
        .send(request("pool.delete", Some("a"), json!({})))
        .await;
    assert_eq!(delete.status, Status::Committed);
    let probe = vectors(1, 2).remove(0);
    let gone = engine.activate("a", &probe, &[]).await;
    assert_eq!(gone.error.unwrap().code, "not_found");
    assert_eq!(engine.stats().await["mapping"]["mappings"], 0);
    assert!(engine.store.stats().charged_bytes < charged);
    engine.stop();
    for checkpoint in [false, true] {
        let reopened = Engine::open(root.path(), DsrMapping::Grown);
        assert_eq!(reopened.stats().await["mapping"]["mappings"], 0);
        if checkpoint {
            reopened.store.pause_writes().unwrap();
            reopened.store.checkpoint().unwrap();
            reopened.store.resume_writes().unwrap();
        }
        reopened.stop();
    }
    let reopened = Engine::fixture(root.path(), DsrMapping::Grown).await;
    let fresh = reopened.activate("a", &probe, &[]).await.result.unwrap();
    assert_eq!(
        (fresh["learned"].as_bool(), fresh["units"].as_u64()),
        (Some(false), Some(0))
    );
    reopened.stop();
}
