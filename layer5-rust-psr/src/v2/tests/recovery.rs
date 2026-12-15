use super::*;
use mfn_core::v2::ReceiptState;
use serde_json::{json, Value};

fn triangle_query() -> CompleteRequest {
    CompleteRequest {
        context_count: 2,
        candidate_count: 1,
        edges: triangle_obs(0).edges,
        top_k: 4,
    }
}

fn seen(store: &PsrStore) -> Value {
    json!({
        "stats": store.stats(),
        "sq_zz": complete(store, "p", &square_vs_zigzag_query(8)),
        "tri": complete(store, "p", &triangle_query()),
    })
}

async fn tail(store: &PsrStore) {
    for at in 0..3 {
        let receipt = observe(store, "p", &triangle_obs(200 + at));
        committed(store, &receipt).await;
    }
}

#[tokio::test]
async fn journal_and_checkpoint_restarts_preserve_format_5_shapes_and_scores() {
    let temp = directory();
    let mut store = open(temp.path());
    create(&store, "p");
    seed_square_and_zigzag(&store, "p").await;
    let before = seen(&store);
    assert_eq!(before["stats"]["shapes"], 3);
    assert_eq!(before["sq_zz"]["completions"][0]["kind"], "square");
    assert_eq!(before["sq_zz"]["completions"][0]["support"], 6);
    assert_eq!(before["sq_zz"]["completions"][1]["kind"], "chain");
    assert_eq!(before["sq_zz"]["completions"][1]["support"], 2);
    stop(&mut store);
    drop(store);
    let mut store = open(temp.path());
    assert_eq!(seen(&store), before, "journal replay");
    store.checkpoint().unwrap();
    tail(&store).await;
    let after = seen(&store);
    assert_eq!(after["tri"]["completions"][0]["kind"], "triangle");
    assert_eq!(after["tri"]["completions"][0]["support"], 3);
    stop(&mut store);
    drop(store);
    for round in 0..3 {
        let mut store = open(temp.path());
        assert_eq!(seen(&store), after, "checkpoint and tail, round {round}");
        store.checkpoint().unwrap();
        stop(&mut store);
    }
}

#[tokio::test]
async fn retry_after_restart_returns_original_committed_receipt() {
    let temp = directory();
    let mut store = open(temp.path());
    create(&store, "p");
    let id = OperationId::new();
    let request = square_obs(9);
    let receipt = store
        .admit_observe_until("p", &request, id, deadline())
        .unwrap();
    committed(&store, &receipt).await;
    store.checkpoint().unwrap();
    stop(&mut store);
    drop(store);
    let mut store = open(temp.path());
    let again = store
        .admit_observe_until("p", &request, id, deadline())
        .unwrap();
    assert_eq!(
        (again.sequence, again.state),
        (receipt.sequence, ReceiptState::Committed)
    );
    assert_eq!(store.stats().observations, 1);
    stop(&mut store);
}

#[tokio::test]
async fn deleted_pool_stays_deleted_through_checkpoint_and_restart() {
    let temp = directory();
    let mut store = open(temp.path());
    create(&store, "p");
    seed_square_and_zigzag(&store, "p").await;
    store.checkpoint().unwrap();
    let delete = mfn_core::v2::payload::Action::PoolDelete(mfn_core::v2::payload::Empty {});
    let receipt = store
        .admit_action_until("p", delete, OperationId::new(), deadline())
        .unwrap();
    committed(&store, &receipt).await;
    create(&store, "p");
    for at in 0..2 {
        let receipt = observe(&store, "p", &triangle_obs(1 + at));
        committed(&store, &receipt).await;
    }
    store.checkpoint().unwrap();
    stop(&mut store);
    drop(store);
    let mut store = open(temp.path());
    let stats = store.stats();
    assert_eq!((stats.pools, stats.shapes, stats.observations), (1, 1, 2));
    assert!(complete(&store, "p", &square_vs_zigzag_query(8))
        .completions
        .is_empty());
    assert_eq!(
        complete(&store, "p", &triangle_query()).completions[0].kind,
        "triangle"
    );
    stop(&mut store);
}

#[test]
fn unsupported_prototype_is_preserved_not_backfilled() {
    let temp = directory();
    let path = temp.path().join("legacy.aof");
    std::fs::write(&path, b"prototype").unwrap();
    assert!(PsrStore::open(temp.path(), StoreConfig::default()).is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"prototype");
}
