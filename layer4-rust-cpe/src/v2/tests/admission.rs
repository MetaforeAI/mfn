//! Bounds: the pool's capacity bounds distinct IDs and the canonical byte budget bounds
//! everything; a refusal admits nothing.
use super::*;
use crate::v2::{graph::growth_at_most, StoreError};

#[tokio::test]
async fn the_byte_budget_refuses_before_the_journal_and_keeps_counts_exact() {
    let root = directory();
    let config = StoreConfig {
        max_canonical_bytes: 64 * 1024,
        ..Default::default()
    };
    let mut store = CpeStore::open(root.path(), config.clone()).unwrap().0;
    create(&store, "a", 2).await;
    let t = epoch();
    let mut refused = None;
    for value in 1..10_000 {
        let observe = experience("s", &[1, 2], &[], t + value);
        let operation = OperationId::new();
        match store.admit_experience("a", &observe, operation, deadline()) {
            Ok(receipt) => {
                commit(&store, receipt).await;
            }
            Err(error) => {
                assert!(matches!(error, StoreError::Capacity));
                assert!(store.journal.status(operation).unwrap().is_none());
                refused = Some(value);
                break;
            }
        }
    }
    let refused = refused.expect("the budget refuses");
    assert_eq!(store.stats().rows as u64, 2 * (refused - 1));
    assert!(store.stats().charged_bytes <= 64 * 1024);
    assert_consistent(&store);
    let full = store.stats().charged_bytes;
    store.checkpoint().unwrap();
    stop(&mut store);
    store = CpeStore::open(root.path(), config).unwrap().0;
    assert_eq!(store.stats().charged_bytes, full, "a full store reopens");
    forget(&store, 1).await;
    assert_consistent(&store);
    stop(&mut store);
}

/// The cost per memory the contract states, measured from the charge: a long session
/// whose every transition is new, and one whose transitions repeat.
#[tokio::test]
async fn the_charge_per_memory_is_bounded_by_the_admission_estimate() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10_000).await;
    create(&store, "b", 10_000).await;
    let t = epoch();
    let empty = store.stats().charged_bytes;
    arrive(&store, "s", &[1], &[], t).await;
    for value in 2..=1000 {
        arrive(&store, "s", &[value], &[value - 1], t + value).await;
    }
    let distinct = (store.stats().charged_bytes - empty) / 1000;
    let bound = growth_at_most(1, "chat:s".len(), false);
    assert!(distinct <= bound, "{distinct} <= {bound}");
    let before = store.stats().charged_bytes;
    for round in 0..500 {
        let observe = experience("s", &[1, 2], &[], t + round);
        let receipt = store
            .admit_experience("b", &observe, OperationId::new(), deadline())
            .unwrap();
        commit(&store, receipt).await;
    }
    let repeated = (store.stats().charged_bytes - before) / 1000;
    assert!(repeated < distinct, "{repeated} < {distinct}");
    println!(
        "bytes per memory: distinct transitions {distinct}, repeated {repeated}, bound {bound}"
    );
    assert_consistent(&store);
    stop(&mut store);
}

#[tokio::test]
async fn a_session_is_charged_once_with_its_key() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    let empty = store.stats().charged_bytes;
    arrive(&store, "fresh", &[1], &[], t).await;
    let first = store.stats().charged_bytes - empty;
    arrive(&store, "fresh", &[2], &[], t).await;
    let second = store.stats().charged_bytes - empty - first;
    let session = first - second;
    assert!(session > "chat:fresh".len());
    println!("bytes per session: {session} with a 10-byte key");
    stop(&mut store);
}

#[tokio::test]
async fn shrinking_a_pool_below_its_rows_is_refused() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    arrive(&store, "s", &[1, 2, 3], &[], epoch()).await;
    let smaller = PoolPut {
        vector_space: None,
        capacity: 2,
    };
    assert!(matches!(
        store.admit_pool_put("a", smaller, OperationId::new()),
        Err(StoreError::Capacity)
    ));
    create(&store, "a", 3).await;
    stop(&mut store);
}
