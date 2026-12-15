use super::*;
use crate::v2::StoreError;
use mfn_core::v2::payload::{Action, Empty};

#[tokio::test]
async fn pools_are_isolated_and_stats_match_complete_counts() {
    let temp = directory();
    let mut store = open(temp.path());
    assert!(matches!(
        store.admit_observe_until("missing", &square_obs(1), OperationId::new(), deadline()),
        Err(StoreError::PoolNotFound)
    ));
    create(&store, "a");
    create(&store, "b");
    seed_square_and_zigzag(&store, "a").await;
    let empty = complete(&store, "b", &square_vs_zigzag_query(8));
    assert!(empty.completions.is_empty());
    assert_eq!((empty.patterns, empty.observations), (0, 0));
    let answer = complete(&store, "a", &square_vs_zigzag_query(8));
    assert_eq!(answer.observations, 8);
    assert_eq!(answer.patterns, 3, "k=3 square, k=3 chain, k=2 chain");
    assert_eq!(answer.completions.len(), 2);
    assert_eq!(
        (
            answer.completions[0].candidate,
            answer.completions[0].kind.as_str(),
            answer.completions[0].support
        ),
        (0, "square", 6)
    );
    assert_eq!(
        (
            answer.completions[1].candidate,
            answer.completions[1].kind.as_str(),
            answer.completions[1].support
        ),
        (1, "chain", 2)
    );
    let stats = store.stats();
    assert_eq!(
        (stats.pools, stats.shapes, stats.observations, stats.evicted),
        (2, 3, 8, 0)
    );
    store
        .admit_action_until(
            "a",
            Action::PoolDelete(Empty {}),
            OperationId::new(),
            deadline(),
        )
        .unwrap();
    assert_eq!(store.stats().shapes, 0);
    stop(&mut store);
}

#[tokio::test]
async fn retry_normalizes_together_edges_and_changed_intent_conflicts() {
    let temp = directory();
    let mut store = open(temp.path());
    create(&store, "a");
    let id = OperationId::new();
    let first_req = square_obs(10);
    let mut reordered = square_obs(10);
    reordered.edges[3] = edge(3, 0, EdgeKind::Together);
    reordered.edges.reverse();
    let first = store
        .admit_observe_until("a", &first_req, id, deadline())
        .unwrap();
    let again = store
        .admit_observe_until("a", &reordered, id, deadline())
        .unwrap();
    assert_eq!(first.sequence, again.sequence);
    assert_eq!(store.stats().observations, 1);
    let conflict = store.admit_observe_until("a", &zigzag_obs(10), id, deadline());
    assert!(matches!(
        conflict,
        Err(StoreError::Persistence(
            mfn_persistence::PersistenceError::Conflict
        ))
    ));
    let mut different_extends = square_obs(10);
    different_extends.extends = 2;
    assert!(store
        .admit_observe_until("a", &different_extends, id, deadline())
        .is_err());
    store.pause_writes().unwrap();
    assert!(store
        .admit_observe_until("a", &triangle_obs(11), OperationId::new(), deadline())
        .is_err());
    store.resume_writes_until(deadline()).unwrap();
    let late = Instant::now() - Duration::from_secs(1);
    assert!(store
        .admit_observe_until("a", &triangle_obs(11), OperationId::new(), late)
        .is_err());
    stop(&mut store);
}

#[test]
fn default_4mib_pool_budget_supports_over_31_pools() {
    let temp = directory();
    let mut store = open(temp.path());
    for index in 0..64 {
        create(&store, &format!("pool-{index:03}"));
    }
    let stats = store.stats();
    assert_eq!(stats.pools, 64);
    assert!(stats.reserved_bytes <= stats.maximum_bytes);
    stop(&mut store);
}

#[tokio::test]
async fn journal_capacity_failure_changes_nothing() {
    let temp = directory();
    let config = StoreConfig {
        journal: mfn_persistence::JournalConfig {
            max_bytes: 1000,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut store = PsrStore::open(temp.path(), config).unwrap().0;
    let receipt = store
        .admit_pool_put("a", pool(16), OperationId::new())
        .unwrap();
    committed(&store, &receipt).await;
    let mut edges = Vec::new();
    for from in 0..10u16 {
        for to in (from + 1)..12u16 {
            if edges.len() < 40 {
                edges.push(edge(from, to, EdgeKind::Together));
            }
        }
    }
    let wide = ObserveRequest {
        occurred_at_us: 1,
        node_count: 12,
        edges,
        extends: 4,
    };
    assert!(store
        .admit_observe_until("a", &wide, OperationId::new(), deadline())
        .is_err());
    let stats = store.stats();
    assert_eq!((stats.shapes, stats.observations), (0, 0));
    stop(&mut store);
}
