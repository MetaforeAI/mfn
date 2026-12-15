use super::{activate, config, exchange, experience, request, Running};
use mfn_binary_protocol::v2::Status;
use mfn_core::v2::OperationId;
use serde_json::{json, Value};
use tokio::net::UnixStream;

async fn capabilities(stream: &mut UnixStream) -> (Value, Value) {
    let health = exchange(stream, &request("health.get", None, json!({}))).await;
    let health = health.result.unwrap();
    (
        health["capabilities"].clone(),
        health["internal_capabilities"].clone(),
    )
}

#[tokio::test]
async fn the_private_activate_read_is_advertised_strict_and_never_a_mutation() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    let pool = request("pool.put", Some("a"), json!({"capacity": 10}));
    assert_eq!(exchange(&mut stream, &pool).await.status, Status::Committed);
    // 9 after 2, so that 1 -> 2 is past s's context.
    let chain: [(&str, &[&str]); 3] = [("1", &[]), ("2", &["1"]), ("9", &["2"])];
    for (memory, previous) in chain {
        let observed = exchange(&mut stream, &experience("s", &[memory], previous)).await;
        assert_eq!(observed.status, Status::Committed);
    }
    let late = mfn_core::current_timestamp() + 3_600_000_000;
    let payload = json!({"session": {"kind": "chat", "id": "s"},
        "active": [{"memory_id": "1", "weight": 1.0}], "now_us": late, "top_k": 4});
    let response = exchange(&mut stream, &activate(payload.clone())).await;
    assert_eq!(response.status, Status::Ok);
    assert!(response.receipts.is_empty());
    let expected = json!({"successors": [{"memory_id": "2", "score": 1.0 / 3.0, "via": "1",
        "evidence_count": 1, "due": false, "prefix": 1, "support_total": 1.0 / 3.0,
        "timing": 1.0}], "transitions_examined": 1, "backoff": "no_context"});
    assert_eq!(response.result.unwrap(), expected);
    let mut no_session = payload.clone();
    no_session["session"] = Value::Null;
    let mut missing = payload.clone();
    missing.as_object_mut().unwrap().remove("session");
    let mut unknown = payload.clone();
    unknown["extra"] = json!(true);
    let mut old_shape = payload.clone();
    old_shape["session_id"] = json!("s");
    let mut mutation = activate(payload);
    mutation.operation_id = Some(OperationId::new());
    let refused = [unknown, old_shape, no_session, missing].map(activate);
    for refused in refused.into_iter().chain([mutation]) {
        let response = exchange(&mut stream, &refused).await;
        assert_eq!(response.status, Status::Error);
        assert_eq!(response.error.unwrap().code, "invalid_request");
    }
    let (public, internal) = capabilities(&mut stream).await;
    for name in ["internal.context.activate", "internal.experience.observe"] {
        assert!(internal.as_array().unwrap().contains(&json!(name)));
        assert!(!public.as_array().unwrap().contains(&json!(name)));
    }
    drop(stream);
    server.stop().await;
}

/// Unknown and missing fields, `max_nodes` out of range and mutation fields refuse.
async fn refuse_bad_paths(stream: &mut UnixStream, payload: Value) {
    let mut mutation = path(payload);
    mutation.operation_id = Some(OperationId::new());
    let refused = [
        path(json!({"memory_id": "2", "max_nodes": 4, "session": null})),
        path(json!({"memory_id": "2", "max_nodes": 1})),
        path(json!({"memory_id": "2", "max_nodes": 17})),
        path(json!({"memory_id": "2"})),
        path(json!({"max_nodes": 4})),
        mutation,
    ];
    for refused in refused {
        let response = exchange(stream, &refused).await;
        assert_eq!(response.status, Status::Error);
        assert_eq!(response.error.unwrap().code, "invalid_request");
    }
}

/// An `internal.context.path` read in pool "a".
fn path(payload: Value) -> mfn_binary_protocol::v2::Request {
    let mut read = request("pool.get", Some("a"), payload);
    read.operation = "internal.context.path".into();
    read
}

#[tokio::test]
async fn the_private_path_read_is_advertised_strict_and_never_a_mutation() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    let pool = request("pool.put", Some("a"), json!({"capacity": 10}));
    assert_eq!(exchange(&mut stream, &pool).await.status, Status::Committed);
    let first = exchange(&mut stream, &experience("s", &["1", "2"], &[])).await;
    assert_eq!(first.status, Status::Committed);
    let payload = json!({"memory_id": "2", "max_nodes": 4});
    let response = exchange(&mut stream, &path(payload.clone())).await;
    assert_eq!(response.status, Status::Ok);
    assert!(response.receipts.is_empty());
    let expected = json!({"path": [{"memory_id": "1", "interval_us": null},
        {"memory_id": "2", "interval_us": 0}]});
    assert_eq!(response.result.unwrap(), expected);
    let max_read = exchange(
        &mut stream,
        &path(json!({"memory_id": "2", "max_nodes": 16})),
    )
    .await;
    assert_eq!(
        (max_read.status, max_read.result.unwrap()),
        (Status::Ok, expected)
    );
    let unknown = path(json!({"memory_id": "9", "max_nodes": 2}));
    let response = exchange(&mut stream, &unknown).await;
    assert_eq!(response.result.unwrap(), json!({"path": []}));
    refuse_bad_paths(&mut stream, payload).await;
    let mut missing = path(json!({"memory_id": "2", "max_nodes": 4}));
    missing.pool_id = Some("none".into());
    let response = exchange(&mut stream, &missing).await;
    assert_eq!(response.error.unwrap().code, "not_found");
    let (public, internal) = capabilities(&mut stream).await;
    assert!(internal
        .as_array()
        .unwrap()
        .contains(&json!("internal.context.path")));
    assert!(!public
        .as_array()
        .unwrap()
        .contains(&json!("internal.context.path")));
    drop(stream);
    server.stop().await;
}
