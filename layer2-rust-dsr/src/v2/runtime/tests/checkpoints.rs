use super::{config, exchange, request, Running};
use mfn_binary_protocol::v2::Status;
use mfn_core::v2::OperationId;
use serde_json::json;
use tokio::net::UnixStream;

fn activate_request() -> mfn_binary_protocol::v2::Request {
    request(
        "internal.mapping.activate",
        Some("a"),
        json!({"input": [0.0, 0.6, 0.8], "context": []}),
    )
}

#[tokio::test]
async fn native_snapshot_restart_preserves_the_mapping_and_an_identical_retry_receipt() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let socket = config.layer_socket_path(2).unwrap();
    let mut stream = UnixStream::connect(&socket).await.unwrap();
    let space = json!({"id": "s", "dimensions": 3, "mode": "caller"});
    let put_pool = request(
        "pool.put",
        Some("a"),
        json!({"capacity": 2, "vector_space": space}),
    );
    assert_eq!(
        exchange(&mut stream, &put_pool).await.status,
        Status::Committed
    );
    let mut learn = request(
        "internal.mapping.learn",
        Some("a"),
        json!({"events": [{"input": [0.0, 0.6, 0.8], "used": [[1.0, 0.0, 0.0]]}]}),
    );
    learn.operation_id = Some(OperationId::new());
    let original = exchange(&mut stream, &learn).await;
    assert_eq!(original.status, Status::Committed, "{:?}", original.error);
    let activate = activate_request();
    let before = exchange(&mut stream, &activate).await.result.unwrap();
    assert_eq!(before["learned"], true);
    let snapshot = exchange(&mut stream, &request("admin.snapshot", None, json!({}))).await;
    assert_eq!(snapshot.status, Status::Ok);
    assert_eq!(
        snapshot.result.unwrap()["body"]["snapshot"]["covered_sequence"],
        2
    );
    drop(stream);
    server.stop().await;
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(&socket).await.unwrap();
    let retried = exchange(&mut stream, &learn).await;
    assert_eq!(retried.status, Status::Committed);
    assert_eq!(retried.receipts, original.receipts);
    assert_eq!(
        exchange(&mut stream, &activate).await.result.unwrap(),
        before
    );
    drop(stream);
    server.stop().await;
}
