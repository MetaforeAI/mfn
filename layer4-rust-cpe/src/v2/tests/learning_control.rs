//! Planted sequence labels, matched clocks/ID exposures, held-out sessions.
//! Development evidence on known identities, not semantic/final qualification.
use super::*;
use serde_json::json;

const MODES: [&str; 3] = ["trained", "unassociated", "shuffled"];

fn scene_ids(seed: u64, branch: u64) -> [u64; 3] {
    [
        seed * 100 + branch + 1,
        seed * 100 + 20,
        seed * 100 + branch + 51,
    ]
}

async fn learn(store: &CpeStore, pool: &str, session: &str, arrived: &[u64], t: u64) {
    let event = experience(session, arrived, &[], t);
    let receipt = store
        .admit_experience(pool, &event, OperationId::new(), deadline())
        .unwrap();
    commit(store, receipt).await;
}

async fn teach(store: &CpeStore, mode: usize, seed: u64, t: u64) {
    let mut rng = super::replica::Rng(seed * 7919);
    for round in 0..2 {
        let mut order = [0, 1, 2, 3];
        for last in (1..4).rev() {
            order.swap(last, rng.below(last as u64 + 1) as usize);
        }
        for branch in 0..4 {
            let mut sequence = scene_ids(seed, branch);
            if mode == 2 {
                sequence[2] = scene_ids(seed, order[branch as usize])[2];
            }
            let session = format!("train-{seed}-{round}-{branch}");
            teach_event(store, MODES[mode], &session, &sequence, mode == 1, t).await;
        }
    }
}

async fn teach_event(
    store: &CpeStore,
    pool: &str,
    session: &str,
    sequence: &[u64],
    alone: bool,
    t: u64,
) {
    if alone {
        for &memory in sequence {
            learn(store, pool, session, &[memory], t).await;
        }
    } else {
        learn(store, pool, session, sequence, t).await;
    }
}

async fn queries(store: &CpeStore, t: u64) {
    for seed in 1..=12 {
        for branch in 0..4 {
            let ids = scene_ids(seed, branch);
            for pool in MODES {
                learn(store, pool, &format!("query-{seed}-{branch}"), &ids[..2], t).await;
            }
        }
    }
}

fn answers(store: &CpeStore, seed: u64, mode: usize, t: u64) -> Vec<Activation> {
    (0..4)
        .map(|branch| {
            let ids = scene_ids(seed, branch);
            let session = format!("query-{seed}-{branch}");
            store
                .activate(
                    MODES[mode],
                    &query(Some(&session), &[(ids[1], 1.0)], t, 1),
                    deadline(),
                )
                .unwrap()
        })
        .collect()
}

fn snapshot(store: &CpeStore, t: u64) -> Vec<Vec<Activation>> {
    (1..=12)
        .flat_map(|seed| (0..3).map(move |mode| answers(store, seed, mode, t)))
        .collect()
}

fn compare(store: &CpeStore, t: u64) -> bool {
    let mut all_targets = true;
    let mut wins = 0;
    for seed in 1..=12 {
        let hits: Vec<usize> = (0..3)
            .map(|mode| {
                answers(store, seed, mode, t)
                    .iter()
                    .enumerate()
                    .filter(|(branch, answer)| {
                        successors(answer).first() == Some(&scene_ids(seed, *branch as u64)[2])
                    })
                    .count()
            })
            .collect();
        println!(
            "MFN_LEARNING {}",
            json!({"layer":"l4", "seed":seed, "qualified":false,
            "queries":4, "trained_hits":hits[0], "unassociated_hits":hits[1], "shuffled_hits":hits[2],
            "scope":"known identities; held-out sessions; matched clocks; WAL/checkpoint restart"})
        );
        wins += usize::from(hits[0] > hits[1] && hits[0] > hits[2]);
        all_targets &= hits[0] == 4;
    }
    all_targets && wins >= 10
}

#[tokio::test]
async fn learning_control_sequences() {
    let root = directory();
    let mut store = open(root.path());
    for pool in MODES {
        create(&store, pool, 108).await;
    }
    let t = epoch();
    for seed in 1..=12 {
        for mode in 0..3 {
            teach(&store, mode, seed, t).await;
        }
    }
    queries(&store, t).await;
    let learned = compare(&store, t);
    let canonical = learned_state(&store);
    let stats = store.stats().charged_bytes;
    let expected = snapshot(&store, t);
    assert_eq!(snapshot(&store, t), expected, "query does not reinforce");
    assert_eq!(store.stats().charged_bytes, stats);
    assert_eq!(learned_state(&store), canonical);
    stop(&mut store);
    let mut store = open(root.path());
    assert_eq!(snapshot(&store, t), expected, "WAL restart");
    store.checkpoint().unwrap();
    stop(&mut store);
    let mut store = open(root.path());
    assert_eq!(snapshot(&store, t), expected, "checkpoint restart");
    assert_consistent(&store);
    stop(&mut store);
    assert!(
        learned,
        "frozen planted-target/paired-win gates failed; see every seed above"
    );
}

fn learned_state(store: &CpeStore) -> String {
    let state = store.state.read();
    let mut snapshot = String::new();
    for name in MODES {
        let graph = &state.pools[name].graph;
        snapshot += &format!("{name}: {:?}", graph.pool().entries().collect::<Vec<_>>());
        snapshot += &learned_rows(graph);
    }
    snapshot
}

fn learned_rows(graph: &crate::v2::graph::Graph) -> String {
    let mut snapshot = String::new();
    for memory in 1..=1300 {
        for key in graph.rows_of(id(memory)) {
            snapshot += &format!("{key:?}: {:?}", graph.row(key));
        }
    }
    snapshot
}
