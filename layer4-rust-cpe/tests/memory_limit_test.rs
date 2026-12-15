mod support;
use layer4_cpe::v2::{CpeStore, StoreConfig, StoreError};
use mfn_core::v2::OperationId;
use support::*;

#[tokio::test]
async fn pool_capacity_refuses_without_eviction_and_deleting_makes_room() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, 2).await;
    arrive(&store, "s", &[1], &[]).await;
    arrive(&store, "s", &[2], &[1]).await;
    let before = store.stats().charged_bytes;
    let third = experience("s", &[3], &[2]);
    assert!(matches!(
        store.admit_experience("a", &third, OperationId::new(), deadline()),
        Err(StoreError::Capacity)
    ));
    assert_eq!(store.stats().charged_bytes, before);
    assert_eq!(follow(&store, None, 1), [2]);
    forget(&store, 1).await;
    arrive(&store, "s", &[3], &[2]).await;
    assert_eq!(store.stats().rows, 2);
    assert_eq!(follow(&store, None, 2), [3]);
    stop(&mut store);
}

#[tokio::test]
async fn the_canonical_budget_refuses_and_keeps_what_was_admitted() {
    let root = directory();
    let config = StoreConfig {
        max_canonical_bytes: 16 * 1024,
        ..Default::default()
    };
    let mut store = CpeStore::open(root.path(), config).unwrap().0;
    create(&store, 100).await;
    let mut admitted = 0;
    for value in 1..=100 {
        let observe = experience("s", &[value], &[]);
        match store.admit_experience("a", &observe, OperationId::new(), deadline()) {
            Ok(receipt) => {
                commit(&store, receipt).await;
                admitted += 1;
            }
            Err(error) => {
                assert!(matches!(error, StoreError::Capacity));
                break;
            }
        }
    }
    assert!(admitted > 0 && admitted < 100, "{admitted}");
    assert_eq!(store.stats().rows, admitted);
    assert!(store.stats().charged_bytes <= 16 * 1024);
    stop(&mut store);
}
