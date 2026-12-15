//! An acknowledged learn never leaves a store that cannot reopen: the
//! review's reproduction (all-3e38 and all-(-3e38) embeddings at 16
//! dimensions) learns two directions and reopens identical from the journal
//! and from a checkpoint; and a learn whose next state could not be restored
//! is refused before anything is journalled.
use super::{request, Engine, VARIANTS};
use crate::v2::learned::{Learned, PoolMapping};
use crate::v2::tests::directory;
use mfn_binary_protocol::v2::Status;
use mfn_core::v2::DsrMapping;
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const POOL: &str = "x";
const WIDTH: usize = 16;

async fn wide_pool(engine: &Engine) {
    let space = json!({"id": "extreme", "dimensions": WIDTH, "mode": "caller"});
    let payload = json!({"capacity": 4, "vector_space": space});
    let created = engine.send(request("pool.put", Some(POOL), payload)).await;
    assert_eq!(created.status, Status::Committed, "{:?}", created.error);
}

/// The digest of the pool's saved mapping and one readout.
async fn fingerprint(engine: &Engine) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    let digest = engine.store.mapping_digest_until(POOL, deadline).unwrap();
    let probe = vec![0.25f32; WIDTH];
    let read = engine.activate(POOL, &probe, &[]).await;
    assert_eq!(read.status, Status::Ok, "{:?}", read.error);
    json!({"digest": digest, "read": read.result})
}

async fn checkpoint(root: &Path, mapping: DsrMapping) {
    let engine = Engine::open(root, mapping);
    engine.store.flush(Duration::from_secs(10)).await.unwrap();
    engine.store.pause_writes().unwrap();
    assert!(engine.store.checkpoint().unwrap().body.snapshot.is_some());
    engine.store.resume_writes().unwrap();
    engine.stop();
}

#[tokio::test]
async fn the_reviewed_overflow_learns_directions_and_the_store_reopens_identical() {
    for mapping in VARIANTS {
        let root = directory();
        let engine = Engine::open(root.path(), mapping);
        wide_pool(&engine).await;
        let (high, low) = (vec![3e38f32; WIDTH], vec![-3e38f32; WIDTH]);
        for (input, used) in [(&high, &low), (&low, &high)] {
            let payload = super::learn_of(&[json!({"input": input, "used": [used]})]);
            let learned = engine
                .send(request("internal.mapping.learn", Some(POOL), payload))
                .await;
            assert_eq!(learned.status, Status::Committed, "{:?}", learned.error);
        }
        let live = fingerprint(&engine).await;
        engine.stop();
        let reopened = Engine::open(root.path(), mapping);
        assert_eq!(fingerprint(&reopened).await, live, "from the journal");
        reopened.stop();
        checkpoint(root.path(), mapping).await;
        let reopened = Engine::open(root.path(), mapping);
        assert_eq!(fingerprint(&reopened).await, live, "from a checkpoint");
        reopened.stop();
    }
}

/// Installs, in place of pool "a"'s mapping, the same mapping with a
/// non-finite centre: what a learn could leave if any arithmetic overflowed.
fn poison(engine: &Engine) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut state = engine.store.state.try_write_until(deadline).unwrap();
    let pool = state.pools.get_mut("a").unwrap();
    let installed = pool.mapping.as_ref().unwrap();
    let Learned::Grown(mut grown) = installed.learned.as_ref().clone() else {
        panic!("a grown mapping");
    };
    grown.poison_centre();
    pool.mapping = Some(PoolMapping::new(Arc::new(Learned::Grown(grown))));
}

#[tokio::test]
async fn a_learn_whose_next_state_cannot_restore_is_refused_and_journals_nothing() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    engine.learn(0..2).await;
    poison(&engine);
    let deadline = Instant::now() + Duration::from_secs(10);
    let digest = engine.store.mapping_digest_until("a", deadline).unwrap();
    let before = engine.store.flush(Duration::from_secs(5)).await.unwrap();
    let response = engine.send(super::learn_request(2)).await;
    assert_eq!(response.status, Status::Error);
    let error = response.error.unwrap();
    assert_eq!(error.code, "invalid_request", "{}", error.message);
    assert!(response.receipts.is_empty(), "nothing admitted");
    let after = engine.store.flush(Duration::from_secs(5)).await.unwrap();
    assert_eq!(after.sequence, before.sequence, "nothing journalled");
    let unchanged = engine.store.mapping_digest_until("a", deadline).unwrap();
    assert_eq!(unchanged, digest, "the state is unchanged");
    assert_eq!(engine.stats().await["mapping"]["events"], 2);
    engine.stop();
}
