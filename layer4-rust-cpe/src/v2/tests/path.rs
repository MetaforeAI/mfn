//! `internal.context.path`: the memories that led to one memory, oldest first.
use super::*;
use crate::v2::{
    path::{ContextPath, PathEntry},
    StoreError,
};

fn query(memory: u64, max_nodes: usize) -> ContextPath {
    ContextPath {
        memory_id: id(memory),
        max_nodes,
    }
}

fn walk(store: &CpeStore, memory: u64, max_nodes: usize) -> Vec<PathEntry> {
    store
        .path("a", &query(memory, max_nodes), deadline())
        .unwrap()
        .path
}

fn entries(path: &[PathEntry]) -> Vec<(u64, Option<u64>)> {
    path.iter()
        .map(|entry| (entry.memory_id.get(), entry.interval_us))
        .collect()
}

/// Five memories in session "s" across two experiences, seven seconds apart.
async fn five(store: &CpeStore) {
    let t = epoch();
    arrive(store, "s", &[1, 2], &[], t).await;
    arrive(store, "s", &[3, 4, 5], &[1, 2], t + 7 * SECOND).await;
}

const FIVE: [(u64, Option<u64>); 5] = [
    (1, None),
    (2, Some(0)),
    (3, Some(7 * SECOND)),
    (4, Some(0)),
    (5, Some(0)),
];

#[tokio::test]
async fn a_chain_across_two_experiences_comes_back_oldest_first_with_its_intervals() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    five(&store).await;
    assert_eq!(entries(&walk(&store, 5, 8)), FIVE);
    assert_eq!(entries(&walk(&store, 3, 8)), FIVE[..3]);
    stop(&mut store);
}

#[tokio::test]
async fn max_nodes_cuts_the_oldest_end_and_the_first_entry_has_no_interval() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    five(&store).await;
    assert_eq!(
        entries(&walk(&store, 5, 3)),
        [(3, None), (4, Some(0)), (5, Some(0))]
    );
    assert_eq!(entries(&walk(&store, 5, 2)), [(4, None), (5, Some(0))]);
    assert_eq!(entries(&walk(&store, 5, 5)), FIVE);
    stop(&mut store);
}

#[tokio::test]
async fn an_unknown_memory_has_no_path_and_one_without_a_predecessor_a_path_of_one() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    five(&store).await;
    arrive(&store, "s", &[8], &[], epoch() + 9 * SECOND).await;
    arrive(&store, "t", &[9], &[6], epoch() + 9 * SECOND).await;
    assert!(walk(&store, 42, 8).is_empty());
    assert_eq!(entries(&walk(&store, 1, 8)), [(1, None)]);
    assert_eq!(entries(&walk(&store, 8, 8)), [(8, None)]);
    assert_eq!(
        entries(&walk(&store, 6, 8)),
        [(6, None)],
        "known only as the memory another follows"
    );
    assert_eq!(entries(&walk(&store, 9, 8)), [(6, None), (9, None)]);
    let missing = store.path("none", &query(5, 8), deadline());
    assert!(matches!(missing, Err(StoreError::PoolNotFound)));
    stop(&mut store);
}

#[tokio::test]
async fn a_forgotten_memory_ends_the_walk_and_is_not_in_the_path() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    five(&store).await;
    forget(&store, 3).await;
    assert_eq!(entries(&walk(&store, 5, 8)), [(4, None), (5, Some(0))]);
    assert!(walk(&store, 3, 8).is_empty());
    assert_eq!(entries(&walk(&store, 2, 8)), FIVE[..2]);
    stop(&mut store);
}

#[tokio::test]
async fn a_guarded_forget_ends_the_walk() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    five(&store).await;
    let proof = crate::v2::ForgetEvidence {
        memory_id: id(2),
        guard: store.inspect_evidence("a", id(2), deadline()).unwrap(),
    };
    let receipt = store
        .admit_forget_evidence("a", proof, OperationId::new(), deadline())
        .unwrap();
    commit(&store, receipt).await;
    assert_eq!(
        entries(&walk(&store, 5, 8)),
        [(3, None), (4, Some(0)), (5, Some(0))]
    );
    stop(&mut store);
}

#[tokio::test]
async fn the_walk_keeps_to_the_session_of_the_latest_arrival_and_goes_back_in_time() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 20).await;
    five(&store).await;
    let t = epoch() + 20 * SECOND;
    arrive(&store, "t", &[9], &[], t).await;
    arrive(&store, "t", &[3], &[9], t + SECOND).await;
    assert_eq!(entries(&walk(&store, 5, 8)), FIVE, "3 as it arrived in s");
    assert_eq!(entries(&walk(&store, 3, 8)), [(9, None), (3, Some(SECOND))]);
    arrive(&store, "u", &[11], &[], t).await;
    arrive(&store, "u", &[12], &[11], t + SECOND).await;
    arrive(&store, "u", &[11], &[12], t + 2 * SECOND).await;
    arrive(&store, "u", &[13], &[11], t + 3 * SECOND).await;
    assert_eq!(
        entries(&walk(&store, 13, 8)),
        [
            (11, None),
            (12, Some(SECOND)),
            (11, Some(SECOND)),
            (13, Some(SECOND))
        ],
        "each memory as it arrived before the one after it"
    );
    stop(&mut store);
}

#[tokio::test]
async fn a_repeating_chain_is_bounded_by_max_nodes() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 100).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    for round in 1..40 {
        let (from, to) = if round % 2 == 1 { (1, 2) } else { (2, 1) };
        arrive(&store, "s", &[to], &[from], t + round * SECOND).await;
    }
    let path = entries(&walk(&store, 1, 8));
    assert_eq!(path.len(), 8);
    assert_eq!(path[0], (2, None));
    assert!(path[1..].iter().all(|entry| entry.1 == Some(SECOND)));
    let deeper = entries(&walk(&store, 1, 16));
    assert_eq!(deeper.len(), 16);
    assert_eq!(deeper[0], (2, None));
    assert!(deeper[1..].iter().all(|entry| entry.1 == Some(SECOND)));
    stop(&mut store);
}

#[tokio::test]
async fn max_nodes_out_of_range_and_unknown_fields_refuse() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    five(&store).await;
    for max_nodes in [0, 1, 17, usize::MAX] {
        let refused = store.path("a", &query(5, max_nodes), deadline());
        assert!(
            matches!(refused, Err(StoreError::Contract(_))),
            "{max_nodes}"
        );
    }
    let parse = |value: serde_json::Value| serde_json::from_value::<ContextPath>(value);
    assert!(parse(serde_json::json!({"memory_id": "5", "max_nodes": 4})).is_ok());
    assert!(parse(serde_json::json!({"memory_id": "5", "max_nodes": 16})).is_ok());
    for refused in [
        serde_json::json!({"memory_id": "5", "max_nodes": 4, "session": null}),
        serde_json::json!({"memory_id": "5"}),
        serde_json::json!({"max_nodes": 4}),
        serde_json::json!({"memory_id": "5", "max_nodes": -1}),
        serde_json::json!({"memory_id": "0", "max_nodes": 4}),
    ] {
        assert!(parse(refused.clone()).is_err(), "{refused}");
    }
    stop(&mut store);
}

#[tokio::test]
async fn the_path_after_a_restart_and_a_checkpoint_equals_the_path_before() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 20).await;
    five(&store).await;
    arrive(&store, "t", &[3], &[9], epoch() + 30 * SECOND).await;
    forget(&store, 1).await;
    let paths = |store: &CpeStore| [5, 3, 2, 9].map(|memory| entries(&walk(store, memory, 8)));
    let before = paths(&store);
    assert_eq!(
        before[0],
        [(2, None), (3, Some(7 * SECOND)), (4, Some(0)), (5, Some(0))]
    );
    assert_eq!(before[1], [(9, None), (3, None)], "9's time was never seen");
    assert_eq!(
        (&before[2], &before[3]),
        (&vec![(2, None)], &vec![(9, None)])
    );
    stop(&mut store);
    store = open(root.path());
    assert_eq!(paths(&store), before, "replayed from the journal");
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    assert_eq!(paths(&store), before, "restored from the checkpoint");
    assert_consistent(&store);
    stop(&mut store);
}
