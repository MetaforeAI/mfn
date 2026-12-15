//! Restart: the same successors and scores after reopening from the WAL alone, from a
//! checkpoint alone, and from a checkpoint plus a WAL tail.
use super::*;
use crate::v2::graph::Stats;

type Pairs = Vec<(u64, u64, Stats)>;

/// All pool transition statistics, the counts and the bytes.
fn summary(store: &CpeStore) -> (Pairs, usize, String) {
    let state = store.state.read();
    let graph = &state.pools["a"].graph;
    let pairs = graph
        .pool()
        .entries()
        .map(|(&(a, b), &stats)| (a.get(), b.get(), stats))
        .collect();
    (pairs, state.bytes, format!("{:?}", graph.counts()))
}

fn answers(store: &CpeStore, t: u64) -> Vec<Activation> {
    let mut answers = Vec::new();
    for session in [Some("s"), Some("t"), None] {
        for active in [
            &[(1, 1.0)][..],
            &[(2, 0.5), (5, 1.0)],
            &[(3, 1.0), (9, 0.2)],
        ] {
            for now in [t + 225 * SECOND, t + 236 * SECOND, t + 3600 * SECOND] {
                answers.push(activate(store, session, active, now));
            }
        }
    }
    answers
}

async fn learn(store: &CpeStore, t: u64, round: u64) {
    let base = t + round * 100 * SECOND;
    arrive(store, "s", &[1], &[], base).await;
    arrive(store, "s", &[2, 3], &[1], base + (10 + round) * SECOND).await;
    arrive(store, "t", &[5], &[3, 7], base + 20 * SECOND).await;
    arrive(store, "t", &[9, 1], &[5], base + 25 * SECOND).await;
}

fn assert_same(store: &CpeStore, t: u64, expected: &(Vec<Activation>, (Pairs, usize, String))) {
    assert_eq!(
        answers(store, t),
        expected.0,
        "the same successors and scores"
    );
    assert_eq!(
        summary(store),
        expected.1,
        "the same index, counts and bytes"
    );
    assert_consistent(store);
}

#[tokio::test]
async fn a_reopened_store_answers_exactly_as_before_from_wal_checkpoint_and_both() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 100).await;
    let t = epoch();
    for round in 0..3 {
        learn(&store, t, round).await;
    }
    forget(&store, 9).await;
    let expected = (answers(&store, t), summary(&store));
    assert!(expected
        .0
        .iter()
        .any(|answer| !answer.successors.is_empty()));
    assert!(expected
        .0
        .iter()
        .any(|answer| answer.successors.iter().any(|s| s.due)));
    stop(&mut store);
    store = open(root.path());
    assert_same(&store, t, &expected);
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    assert_same(&store, t, &expected);
    learn(&store, t, 3).await;
    let expected = (answers(&store, t), summary(&store));
    stop(&mut store);
    store = open(root.path());
    assert_same(&store, t, &expected);
    stop(&mut store);
}

#[tokio::test]
async fn empty_checkpoints_and_durable_leases_survive_restart() {
    let root = directory();
    let mut store = open(root.path());
    let manifest = store.checkpoint().unwrap();
    assert_eq!(manifest.body.snapshot.unwrap().covered_sequence, 0);
    let lease = uuid::Uuid::new_v4();
    let pinned = store.pin_checkpoint_until(lease, deadline()).unwrap();
    stop(&mut store);
    store = open(root.path());
    assert_eq!(
        serde_json::to_value(store.pin_checkpoint_until(lease, deadline()).unwrap()).unwrap(),
        serde_json::to_value(pinned).unwrap()
    );
    store.release_checkpoint_until(lease, deadline()).unwrap();
    store.release_checkpoint_until(lease, deadline()).unwrap();
    stop(&mut store);
}
