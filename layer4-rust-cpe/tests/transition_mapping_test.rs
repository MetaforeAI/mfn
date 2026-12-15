mod support;
use support::*;

#[tokio::test]
async fn the_embedded_store_recovers_its_mapping_and_keeps_deletions_without_splicing() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, 10).await;
    arrive(&store, "s", &[1], &[]).await;
    arrive(&store, "s", &[2], &[1]).await;
    arrive(&store, "s", &[3], &[2]).await;
    assert_eq!(follow(&store, Some("s"), 1), [2]);
    assert_eq!(follow(&store, Some("other"), 1), [2], "the pool fills in");
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    assert_eq!(follow(&store, None, 2), [3]);
    forget(&store, 2).await;
    assert!(follow(&store, None, 1).is_empty());
    assert!(follow(&store, None, 2).is_empty());
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    assert!(follow(&store, None, 1).is_empty());
    assert_eq!(store.stats().rows, 2);
    stop(&mut store);
}
