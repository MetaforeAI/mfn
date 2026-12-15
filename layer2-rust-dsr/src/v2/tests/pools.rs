//! Pools: explicit, isolated, immutable in their vector space, idempotent by
//! operation ID, charged, listed in pages, and durable from the journal tail
//! and from a checkpoint.
use super::directory;
use crate::v2::{DsrStore, StoreConfig, StoreError};
use mfn_core::v2::{
    payload::{Page, PoolPut},
    OperationId, VectorMode, VectorSpace,
};
use mfn_persistence::PersistenceError;
use std::{path::Path, time::Duration};

fn space(dimensions: usize) -> PoolPut {
    PoolPut {
        vector_space: Some(VectorSpace {
            id: "pool-space".into(),
            dimensions,
            mode: VectorMode::Caller,
        }),
        capacity: 8,
    }
}

fn open(root: &Path) -> DsrStore {
    DsrStore::open(root, StoreConfig::default()).unwrap().0
}

fn stop(mut store: DsrStore) {
    store.shutdown(Duration::from_secs(5)).unwrap();
}

#[tokio::test]
async fn pools_are_explicit_immutable_in_their_space_and_idempotent() {
    let root = directory();
    let store = open(root.path());
    assert_eq!(store.pool("a").unwrap(), None);
    let id = OperationId::new();
    let first = store.admit_pool_put("a", space(4), id).unwrap();
    assert_eq!(store.admit_pool_put("a", space(4), id).unwrap(), first);
    let reused = store.admit_pool_put("b", space(4), id);
    assert!(
        matches!(
            reused,
            Err(StoreError::Persistence(PersistenceError::Conflict))
        ),
        "{reused:?}"
    );
    let other_space = store.admit_pool_put("a", space(5), OperationId::new());
    assert!(
        matches!(other_space, Err(StoreError::Conflict)),
        "{other_space:?}"
    );
    let mut empty = space(4);
    empty.capacity = 0;
    let refused = store.admit_pool_put("c", empty, OperationId::new());
    assert!(
        matches!(refused, Err(StoreError::Contract(_))),
        "{refused:?}"
    );
    assert_eq!(store.pool("c").unwrap(), None);
    let mut wider = space(4);
    wider.capacity = 64;
    store
        .admit_pool_put("a", wider, OperationId::new())
        .unwrap();
    assert_eq!(store.pool("a").unwrap().unwrap().capacity, 64);
    assert_eq!(store.stats().pools, 1);
    store.flush(Duration::from_secs(5)).await.unwrap();
    stop(store);
}

#[tokio::test]
async fn pools_are_charged_and_deleting_one_releases_its_charge() {
    let root = directory();
    let store = open(root.path());
    let empty = store.stats().charged_bytes;
    store
        .admit_pool_put("a", space(4), OperationId::new())
        .unwrap();
    let one = store.stats().charged_bytes;
    assert!(one > empty, "{one} > {empty}");
    store.admit_pool_delete("a", OperationId::new()).unwrap();
    assert_eq!(store.pool("a").unwrap(), None);
    assert!(store.stats().charged_bytes < one);
    store
        .admit_pool_delete("absent", OperationId::new())
        .unwrap();
    store.flush(Duration::from_secs(5)).await.unwrap();
    stop(store);
}

#[tokio::test]
async fn pool_pages_are_ordered_bounded_and_continue_by_cursor() {
    let root = directory();
    let store = open(root.path());
    for name in ["d", "a", "c", "b", "e"] {
        store
            .admit_pool_put(name, space(2), OperationId::new())
            .unwrap();
    }
    let page = |after: Option<String>| Page { after, top_k: 2 };
    let (first, next) = store.pools(&page(None)).unwrap();
    assert_eq!(
        (first, next.clone()),
        (vec!["a".into(), "b".into()], Some("b".into()))
    );
    let (second, next) = store.pools(&page(next)).unwrap();
    assert_eq!(
        (second, next.clone()),
        (vec!["c".into(), "d".into()], Some("d".into()))
    );
    let (last, next) = store.pools(&page(next)).unwrap();
    assert_eq!((last, next), (vec!["e".to_string()], None));
    store.flush(Duration::from_secs(5)).await.unwrap();
    stop(store);
}

#[tokio::test]
async fn pools_survive_restart_from_the_tail_and_from_a_checkpoint() {
    let root = directory();
    let store = open(root.path());
    store
        .admit_pool_put("a", space(3), OperationId::new())
        .unwrap();
    store
        .admit_pool_put("b", space(3), OperationId::new())
        .unwrap();
    let boundary = store.flush(Duration::from_secs(5)).await.unwrap();
    assert_eq!(store.verify_committed_state(boundary).unwrap().pools, 2);
    store.pause_writes().unwrap();
    store.checkpoint().unwrap();
    store.resume_writes().unwrap();
    store.admit_pool_delete("b", OperationId::new()).unwrap();
    store
        .admit_pool_put("c", space(3), OperationId::new())
        .unwrap();
    let charged = store.stats().charged_bytes;
    store.flush(Duration::from_secs(5)).await.unwrap();
    stop(store);
    for _ in 0..2 {
        let reopened = open(root.path());
        let (names, _) = reopened
            .pools(&Page {
                after: None,
                top_k: 10,
            })
            .unwrap();
        assert_eq!(names, vec!["a".to_string(), "c".to_string()]);
        assert_eq!(
            reopened.pool("a").unwrap(),
            Some(space(3).resolve(2).unwrap())
        );
        assert_eq!(reopened.stats().charged_bytes, charged);
        stop(reopened);
    }
}
