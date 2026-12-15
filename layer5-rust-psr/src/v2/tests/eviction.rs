use super::*;
use crate::v2::MIN_POOL_BUDGET;

fn small(path: &std::path::Path) -> PsrStore {
    let config = StoreConfig {
        pool_budget_bytes: MIN_POOL_BUDGET,
        ..Default::default()
    };
    PsrStore::open(path, config).unwrap().0
}

#[tokio::test]
async fn full_pool_forgets_least_supported_oldest_first_and_preserves_common_shapes() {
    let temp = directory();
    let mut store = small(temp.path());
    create(&store, "p");
    for at in 0..20 {
        observe(&store, "p", &square_obs(at));
    }
    for at in 0..4 {
        observe(&store, "p", &triangle_obs(20 + at));
    }
    // Insert 200 distinct one-off k=4 shapes to force eviction past MIN_POOL_BUDGET.
    for idx in 0..200u32 {
        let receipt = observe(&store, "p", &unique_k4_obs(idx, 1_000 + u64::from(idx)));
        if idx % 32 == 31 || idx + 1 == 200 {
            committed(&store, &receipt).await;
        }
    }
    let stats = store.stats();
    assert!(stats.evicted > 0, "{stats:?}");
    assert!(stats.charged_bytes <= 1024 + MIN_POOL_BUDGET, "{stats:?}");
    assert_eq!(stats.observations, 224);
    let sq = complete(&store, "p", &square_vs_zigzag_query(4));
    assert_eq!(sq.completions.len(), 1);
    assert_eq!(
        (sq.completions[0].kind.as_str(), sq.completions[0].support),
        ("square", 20)
    );
    let before = store.stats();
    stop(&mut store);
    drop(store);
    let mut store = small(temp.path());
    assert_eq!(store.stats(), before, "evictions replay exactly");
    store.checkpoint().unwrap();
    stop(&mut store);
    drop(store);
    let mut store = small(temp.path());
    assert_eq!(store.stats(), before, "and restore from checkpoint");
    stop(&mut store);
}

#[test]
fn pool_keeps_its_creation_budget_across_reopen() {
    let temp = directory();
    let mut store = small(temp.path());
    create(&store, "p");
    stop(&mut store);
    drop(store);
    let mut store = open(temp.path());
    let reserved = store.stats().reserved_bytes;
    assert!(reserved < 1024 + 2 * MIN_POOL_BUDGET, "{reserved}");
    stop(&mut store);
}
