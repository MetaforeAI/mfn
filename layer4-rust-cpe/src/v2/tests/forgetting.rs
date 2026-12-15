//! `memory.delete`: the memory's rows and every transition that touches it go.
use super::*;

async fn chain(store: &CpeStore) -> u64 {
    let t = epoch();
    arrive(store, "s", &[1], &[], t).await;
    arrive(store, "s", &[2], &[1], t + SECOND).await;
    arrive(store, "s", &[3], &[2], t + 2 * SECOND).await;
    arrive(store, "t", &[4], &[2], t + 3 * SECOND).await;
    t + 3600 * SECOND
}

fn check_forgotten(store: &CpeStore, late: u64) {
    assert!(activate(store, Some("s"), &[(1, 1.0)], late)
        .successors
        .is_empty());
    assert!(activate(store, None, &[(2, 1.0)], late)
        .successors
        .is_empty());
    assert!(activate(store, None, &[(1, 1.0), (3, 1.0), (4, 1.0)], late)
        .successors
        .is_empty());
    let stats = store.stats();
    assert_eq!((stats.rows, stats.transitions, stats.memories), (3, 0, 3));
    assert_consistent(store);
}

#[tokio::test]
async fn deleting_a_memory_removes_its_rows_and_every_transition_touching_it_without_splicing() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let late = chain(&store).await;
    assert_eq!(store.stats().transitions, 3);
    forget(&store, 2).await;
    check_forgotten(&store, late);
    let state = store.state.read();
    let graph = &state.pools["a"].graph;
    assert_eq!(graph.rows_of(id(2)).count(), 0);
    assert_eq!(graph.followers_of(id(2)).count(), 0);
    drop(state);
    stop(&mut store);
    store = open(root.path());
    check_forgotten(&store, late);
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    check_forgotten(&store, late);
    stop(&mut store);
}

#[tokio::test]
async fn a_delete_applied_by_a_checkpoint_leaves_the_same_mapping_as_one_replayed() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let late = chain(&store).await;
    store.checkpoint().unwrap();
    forget(&store, 2).await;
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    check_forgotten(&store, late);
    stop(&mut store);
}

#[tokio::test]
async fn deleting_a_memory_known_only_as_a_previous_one_removes_its_transitions() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[5], &[7], t).await;
    store.checkpoint().unwrap();
    forget(&store, 7).await;
    let after = |store: &CpeStore| {
        let stats = store.stats();
        assert_eq!((stats.rows, stats.transitions, stats.memories), (1, 0, 1));
        assert!(activate(store, None, &[(7, 1.0)], t).successors.is_empty());
    };
    after(&store);
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    after(&store);
    stop(&mut store);
}

#[tokio::test]
async fn deleting_an_absent_memory_or_pool_is_a_durable_no_op() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    arrive(&store, "s", &[1], &[], epoch()).await;
    let bytes = store.stats().charged_bytes;
    forget(&store, 99).await;
    assert_eq!(store.stats().charged_bytes, bytes);
    let receipt = store
        .admit_memory_delete("missing", id(1), OperationId::new())
        .unwrap();
    commit(&store, receipt).await;
    assert_eq!(store.stats().rows, 1);
    stop(&mut store);
}

#[tokio::test]
async fn deleting_the_pool_releases_everything_it_held() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let empty = store.stats().charged_bytes;
    create(&store, "b", 10).await;
    chain(&store).await;
    let receipt = store.admit_pool_delete("a", OperationId::new()).unwrap();
    commit(&store, receipt).await;
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    let stats = store.stats();
    assert_eq!((stats.pools, stats.rows, stats.sessions), (1, 0, 0));
    assert_eq!(
        stats.charged_bytes, empty,
        "one empty pool of the same name length"
    );
    assert_consistent(&store);
    stop(&mut store);
}
