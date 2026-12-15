use super::{config, exchange, experience, request, Running};
use mfn_binary_protocol::v2::{Request, Status};
use serde_json::{json, Value};
use tokio::net::UnixStream;

fn inspect() -> Request {
    let mut inspect = request("pool.get", Some("a"), json!({"memory_id": "1"}));
    inspect.operation = "internal.context.inspect".into();
    inspect
}
fn forget(guard: Value) -> Request {
    let mut forget = request(
        "memory.delete",
        Some("a"),
        json!({"memory_id": "1", "guard": guard}),
    );
    forget.operation = "internal.context.forget".into();
    forget
}
async fn seed(stream: &mut UnixStream, session: &str) {
    let put = experience(session, &["1"], &[]);
    assert_eq!(exchange(stream, &put).await.status, Status::Committed);
}

#[tokio::test]
async fn private_guarded_forget_uses_real_receipts_and_never_deletes_later_evidence_on_retry() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    assert_eq!(
        exchange(
            &mut stream,
            &request("pool.put", Some("a"), json!({"capacity": 10}))
        )
        .await
        .status,
        Status::Committed
    );
    seed(&mut stream, "old").await;
    let guard = exchange(&mut stream, &inspect()).await.result.unwrap();
    assert_eq!(guard["evidence_count"], 1);
    assert_eq!(guard["kind"], "context_evidence");
    let forget = forget(guard);
    let original = exchange(&mut stream, &forget).await;
    assert_eq!(original.status, Status::Committed);
    assert_eq!(
        exchange(&mut stream, &inspect()).await.result.unwrap()["evidence_count"],
        0
    );
    seed(&mut stream, "replacement").await;
    assert_eq!(
        exchange(&mut stream, &forget).await.receipts,
        original.receipts
    );
    let stats = exchange(&mut stream, &request("stats.get", None, json!({})))
        .await
        .result
        .unwrap();
    assert_eq!((&stats["rows"], &stats["sessions"]), (&json!(1), &json!(1)));
    assert_eq!(
        exchange(&mut stream, &inspect()).await.result.unwrap()["evidence_count"],
        1,
        "the newer arrival is kept"
    );
    private_operations_not_advertised(&mut stream).await;
    drop(stream);
    server.stop().await;
}

#[tokio::test]
async fn internal_scope_mutation_fields_unknown_fields_and_stale_proofs_reject_before_admission() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    exchange(
        &mut stream,
        &request("pool.put", Some("a"), json!({"capacity": 10})),
    )
    .await;
    seed(&mut stream, "first").await;
    let guard = exchange(&mut stream, &inspect()).await.result.unwrap();
    let mut invalid = inspect();
    invalid.operation_id = Some(mfn_core::v2::OperationId::new());
    assert_eq!(
        exchange(&mut stream, &invalid).await.error.unwrap().code,
        "invalid_request"
    );
    invalid = inspect();
    invalid.payload["extra"] = json!(true);
    assert_eq!(
        exchange(&mut stream, &invalid).await.error.unwrap().code,
        "invalid_request"
    );
    seed(&mut stream, "later").await;
    let stale = forget(guard);
    let rejected = exchange(&mut stream, &stale).await;
    assert_eq!(rejected.error.unwrap().code, "conflict");
    assert!(rejected.receipts.is_empty());
    let status = request(
        "operation.get",
        None,
        json!({"operation_id": stale.operation_id}),
    );
    assert_eq!(
        exchange(&mut stream, &status).await.result.unwrap()["state"],
        "unknown"
    );
    drop(stream);
    server.stop().await;
}

async fn private_operations_not_advertised(stream: &mut UnixStream) {
    let health = exchange(stream, &request("health.get", None, json!({})))
        .await
        .result
        .unwrap();
    assert!(!health["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value.as_str().unwrap().starts_with("internal.")));
}
