use super::{exchange, request, Running};
use crate::v2::{Dispatcher, DsrStore, StoreConfig};
use mfn_binary_protocol::v2::Status;
use mfn_core::v2::{Durability, ReceiptState};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::net::UnixStream;

/// A pool with a three-dimensional caller vector space.
fn caller_pool(name: &str) -> mfn_binary_protocol::v2::Request {
    let space = json!({"id": "s", "dimensions": 3, "mode": "caller"});
    request(
        "pool.put",
        Some(name),
        json!({"capacity": 1, "vector_space": space}),
    )
}

fn learn(pool: &str, input: [f32; 3]) -> mfn_binary_protocol::v2::Request {
    let mut learn = request(
        "internal.mapping.learn",
        Some(pool),
        json!({"events": [{"input": input}]}),
    );
    learn.operation_id = Some(mfn_core::v2::OperationId::new());
    learn
}

fn activate(pool: &str) -> mfn_binary_protocol::v2::Request {
    request(
        "internal.mapping.activate",
        Some(pool),
        json!({"input": [0.6, 0.8, 0.0], "context": []}),
    )
}

#[tokio::test]
async fn committed_learns_and_their_activations_survive_native_restart() {
    let root = crate::v2::tests::directory();
    let config = super::config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(2).unwrap())
        .await
        .unwrap();
    assert_eq!(
        exchange(&mut stream, &caller_pool("project")).await.status,
        Status::Committed
    );
    let learn = learn("project", [0.6, 0.8, 0.0]);
    let committed = exchange(&mut stream, &learn).await;
    assert_eq!(committed.status, Status::Committed, "{:?}", committed.error);
    assert_eq!(committed.receipts[0].state, ReceiptState::Committed);
    let original = exchange(&mut stream, &activate("project"))
        .await
        .result
        .unwrap();
    assert_eq!(original["learned"], true);
    // A disconnect must not erase or change the learned mapping.
    drop(stream);
    server.stop().await;
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(2).unwrap())
        .await
        .unwrap();
    assert_eq!(
        exchange(&mut stream, &activate("project"))
            .await
            .result
            .unwrap(),
        original
    );
    let retry = exchange(&mut stream, &learn).await;
    assert_eq!(retry.receipts, committed.receipts);
    drop(stream);
    server.stop().await;
}

#[tokio::test]
async fn pool_isolation_retry_conflict_and_receipt_lookup_are_real() {
    let root = crate::v2::tests::directory();
    let config = super::config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(2).unwrap())
        .await
        .unwrap();
    exchange(&mut stream, &caller_pool("a")).await;
    exchange(&mut stream, &caller_pool("b")).await;
    let mut learn = learn("a", [0.0, 0.0, 1.0]);
    learn.durability = Some(Durability::Accepted);
    let admitted = exchange(&mut stream, &learn).await;
    assert!(matches!(
        admitted.status,
        Status::Accepted | Status::Committed
    ));
    learn.durability = Some(Durability::Committed);
    learn.request_id = "retry-with-new-correlation".into();
    let retry = exchange(&mut stream, &learn).await;
    assert_eq!(retry.status, Status::Committed);
    assert_eq!(retry.receipts[0].sequence, admitted.receipts[0].sequence);
    assert_receipt_lookup(&mut stream, learn.operation_id.unwrap(), &retry.receipts).await;
    let other = exchange(&mut stream, &activate("b")).await.result.unwrap();
    assert_eq!(other["learned"], false, "another pool learned nothing");
    learn.payload["events"][0]["input"] = json!([1.0, 0.0, 0.0]);
    let conflict = exchange(&mut stream, &learn).await;
    assert_eq!(conflict.error.unwrap().code, "conflict");
    server.stop().await;
}

#[tokio::test]
async fn admin_controls_publish_real_checkpoints_without_faking_release_readiness() {
    let root = crate::v2::tests::directory();
    let config = super::config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(2).unwrap())
        .await
        .unwrap();
    let health = exchange(&mut stream, &request("health.get", None, json!({})))
        .await
        .result
        .unwrap();
    assert_eq!(health["ready"], true);
    assert_eq!(health["writer_healthy"], true);
    assert!(health["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("admin.snapshot")));
    let snapshot = exchange(&mut stream, &request("admin.snapshot", None, json!({}))).await;
    assert_eq!(snapshot.status, Status::Ok);
    assert!(snapshot.result.unwrap()["body"]["snapshot"]["checkpoint_id"].is_string());
    exchange(&mut stream, &request("admin.pause_writes", None, json!({}))).await;
    let blocked = exchange(
        &mut stream,
        &request("pool.put", Some("a"), json!({"capacity": 1})),
    )
    .await;
    assert_eq!(blocked.error.unwrap().code, "unavailable");
    let flush = exchange(&mut stream, &request("admin.flush", None, json!({}))).await;
    assert_eq!(flush.result.unwrap()["sequence"], 0);
    exchange(
        &mut stream,
        &request("admin.resume_writes", None, json!({})),
    )
    .await;
    assert_eq!(
        exchange(
            &mut stream,
            &request("pool.put", Some("a"), json!({"capacity": 1}))
        )
        .await
        .status,
        Status::Committed
    );
    server.stop().await;
}

#[tokio::test]
async fn expired_deadline_and_invalid_payload_never_admit_a_mutation() {
    let directory = crate::v2::tests::directory();
    let store = Arc::new(
        DsrStore::open(directory.path(), StoreConfig::default())
            .unwrap()
            .0,
    );
    let dispatch = Arc::new(Dispatcher::new(Arc::clone(&store)));
    let put = request("pool.put", Some("a"), json!({"capacity": 1}));
    let response = dispatch
        .handle(put.clone(), Instant::now() - Duration::from_secs(6))
        .await;
    assert_eq!(response.error.unwrap().code, "deadline");
    let mut invalid = put;
    invalid.payload["surprise"] = json!(true);
    let response = dispatch.handle(invalid, Instant::now()).await;
    assert_eq!(response.error.unwrap().code, "invalid_request");
    assert_eq!(store.stats().pools, 0);
    drop(dispatch);
    Arc::try_unwrap(store)
        .ok()
        .unwrap()
        .shutdown(Duration::from_secs(5))
        .unwrap();
}

async fn assert_receipt_lookup(
    stream: &mut UnixStream,
    id: mfn_core::v2::OperationId,
    receipts: &[mfn_core::v2::Receipt],
) {
    let lookup = request("operation.get", None, json!({"operation_id": id}));
    assert_eq!(exchange(stream, &lookup).await.receipts, receipts);
}

#[tokio::test]
async fn native_pool_pagination_works_and_memory_operations_are_refused() {
    let root = crate::v2::tests::directory();
    let config = super::config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(2).unwrap())
        .await
        .unwrap();
    exchange(
        &mut stream,
        &request("pool.put", Some("a"), json!({"capacity": 2})),
    )
    .await;
    let pools = exchange(
        &mut stream,
        &request("pool.list", None, json!({"top_k": 1})),
    )
    .await
    .result
    .unwrap();
    assert_eq!(pools["pools"], json!(["a"]));
    let mut search = request("memory.search", Some("a"), json!({"query": "anything"}));
    search.operation_id = None;
    let refused = exchange(&mut stream, &search).await;
    assert_eq!(refused.error.unwrap().code, "invalid_request");
    committed(&mut stream, &request("pool.delete", Some("a"), json!({}))).await;
    let stats = exchange(&mut stream, &request("stats.get", None, json!({})))
        .await
        .result
        .unwrap();
    assert_eq!(stats["pools"], 0);
    assert!(stats.get("records").is_none(), "{stats}");
    server.stop().await;
}

async fn committed(stream: &mut UnixStream, request: &mfn_binary_protocol::v2::Request) {
    let response = exchange(stream, request).await;
    assert_eq!(response.status, Status::Committed);
    assert!(response
        .receipts
        .iter()
        .all(|receipt| receipt.state == ReceiptState::Committed));
}
