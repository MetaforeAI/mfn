use super::{config, exchange, request, Running};
use mfn_binary_protocol::v2::Status;
use serde_json::json;
use tokio::net::UnixStream;

#[tokio::test]
async fn normalized_defaults_and_request_preferences_do_not_change_retry_identity() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(2).unwrap())
        .await
        .unwrap();
    let mut pool = request("pool.put", Some("normalized"), json!({"capacity": 1}));
    let committed = exchange(&mut stream, &pool).await;
    assert_eq!(committed.status, Status::Committed);
    pool.payload["vector_space"] =
        json!({"id": "caller-patterns", "dimensions": 256, "mode": "caller"});
    pool.request_id = "different-correlation".into();
    pool.timeout_ms = Some(1000);
    pool.durability = Some(mfn_core::v2::Durability::Accepted);
    assert_eq!(
        exchange(&mut stream, &pool).await.receipts,
        committed.receipts
    );
    let space = json!({"id": "s", "dimensions": 3, "mode": "caller"});
    let caller = request(
        "pool.put",
        Some("v"),
        json!({"capacity": 1, "vector_space": space}),
    );
    assert_eq!(
        exchange(&mut stream, &caller).await.status,
        Status::Committed
    );
    let mut learn = request(
        "internal.mapping.learn",
        Some("v"),
        json!({"events": [{"input": [0.6, 0.8, 0.0]}]}),
    );
    learn.operation_id = Some(mfn_core::v2::OperationId::new());
    let committed = exchange(&mut stream, &learn).await;
    assert_eq!(committed.status, Status::Committed, "{:?}", committed.error);
    learn.payload = json!({"events": [{"input": [0.6, 0.8, 0.0], "context": [], "used": []}]});
    assert_eq!(
        exchange(&mut stream, &learn).await.receipts,
        committed.receipts
    );
    server.stop().await;
}
