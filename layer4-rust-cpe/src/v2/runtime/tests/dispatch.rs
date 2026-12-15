use super::{activate, config, exchange, experience, request, Running};
use mfn_binary_protocol::v2::Status;
use serde_json::json;
use tokio::net::UnixStream;

#[tokio::test]
async fn delete_over_the_socket_removes_every_transition_touching_the_memory() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    let pool = request("pool.put", Some("a"), json!({"capacity": 10}));
    assert_eq!(exchange(&mut stream, &pool).await.status, Status::Committed);
    for (arrived, previous) in [("1", None), ("2", Some("1")), ("3", Some("2"))] {
        let previous: Vec<&str> = previous.into_iter().collect();
        let response = exchange(&mut stream, &experience("s", &[arrived], &previous)).await;
        assert_eq!(response.status, Status::Committed);
    }
    let delete = request("memory.delete", Some("a"), json!({"memory_id": "2"}));
    assert_eq!(
        exchange(&mut stream, &delete).await.status,
        Status::Committed
    );
    let read = activate(
        json!({"session": {"kind": "chat", "id": "reader"}, "now_us": 1, "top_k": 8,
        "active": [{"memory_id": "1", "weight": 1.0}, {"memory_id": "2", "weight": 1.0}]}),
    );
    let result = exchange(&mut stream, &read).await.result.unwrap();
    assert_eq!(result["successors"], json!([]), "no 1 -> 3 is spliced in");
    let stats = exchange(&mut stream, &request("stats.get", None, json!({})))
        .await
        .result
        .unwrap();
    assert_eq!(
        (
            &stats["memories"],
            &stats["transitions"],
            &stats["sessions"]
        ),
        (&json!(2), &json!(0), &json!(1))
    );
    let health = exchange(&mut stream, &request("health.get", None, json!({})))
        .await
        .result
        .unwrap();
    assert_eq!(health["ready"], true);
    drop(stream);
    server.stop().await;
}

#[tokio::test]
async fn the_label_operations_are_gone_and_health_lists_what_is_served() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    let pool = request("pool.put", Some("a"), json!({"capacity": 10}));
    assert_eq!(exchange(&mut stream, &pool).await.status, Status::Committed);
    for operation in [
        "context.observe",
        "context.predict",
        "context.history",
        "internal.context.observe_batch",
    ] {
        let mut gone = request("pool.get", Some("a"), json!({"session_id": "s"}));
        gone.operation = operation.into();
        let response = exchange(&mut stream, &gone).await;
        assert_eq!(response.status, Status::Error, "{operation}");
        assert_eq!(response.error.unwrap().code, "invalid_request");
    }
    let health = exchange(&mut stream, &request("health.get", None, json!({})))
        .await
        .result
        .unwrap();
    let served: Vec<&str> = health["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    assert!(served.contains(&"memory.delete") && served.contains(&"pool.put"));
    assert!(!served.iter().any(|name| name.starts_with("context.")));
    let internal = &health["internal_capabilities"];
    assert_eq!(
        internal,
        &json!([
            "internal.experience.observe",
            "internal.context.activate",
            "internal.context.path",
            "internal.context.inspect",
            "internal.context.forget"
        ])
    );
    drop(stream);
    server.stop().await;
}
