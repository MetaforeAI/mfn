use super::{config, exchange, request, NativeServer, Running};
use crate::v2::runtime::snapshots;
use serde_json::json;
use std::{future::pending, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::watch,
};

#[tokio::test]
async fn scheduler_error_panic_and_unexpected_completion_stop_the_native_owner() {
    for mode in 0..3 {
        let root = crate::v2::tests::directory();
        let config = config(root.path());
        let server = NativeServer::bind(&config).unwrap();
        let health = Arc::clone(&server.store.snapshots);
        let (signal, receiver) = watch::channel(false);
        let job = snapshots::supervise(Arc::clone(&server.store), async move {
            match mode {
                0 => anyhow::bail!("injected scheduler failure"),
                1 => panic!("injected scheduler panic"),
                _ => Ok(()),
            }
        });
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            server.serve_with(pending(), signal, receiver, job),
        )
        .await
        .unwrap();
        assert!(result.unwrap_err().to_string().contains("scheduler"));
        assert!(health.metrics().scheduler_failed);
        assert!(!health.metrics().healthy);
        assert!(!health.metrics().scheduler_running);
        assert_eq!(health.metrics().failures, 1);
        assert!(!config.layer_socket_path(2).unwrap().exists());
        // Both leases and writer are released, not merely the socket filename.
        Running::start(&config).stop().await;
    }
}

#[tokio::test]
async fn malformed_peer_is_counted_without_stopping_the_healthy_writer() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let path = config.layer_socket_path(2).unwrap();
    let mut bad = UnixStream::connect(&path).await.unwrap();
    bad.write_all(&0_u32.to_le_bytes()).await.unwrap();
    assert!(bad.read_u8().await.is_err());
    let mut stream = UnixStream::connect(&path).await.unwrap();
    let stats = exchange(&mut stream, &request("stats.get", None, json!({})))
        .await
        .result
        .unwrap();
    assert!(stats["connections"]["peer_disconnects"].as_u64().unwrap() >= 1);
    assert_eq!(stats["connections"]["internal_failures"], 0);
    let health = exchange(&mut stream, &request("health.get", None, json!({})))
        .await
        .result
        .unwrap();
    assert_eq!(health["writer_healthy"], true);
    assert_eq!(health["snapshot_healthy"], true);
    assert_eq!(health["ready"], true);
    drop(stream);
    server.stop().await;
}

#[tokio::test]
async fn graceful_scheduler_stop_is_not_recorded_as_a_durability_failure() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = NativeServer::bind(&config).unwrap();
    let health = Arc::clone(&server.store.snapshots);
    server.serve(async {}).await.unwrap();
    assert!(health.metrics().healthy);
    assert!(!health.metrics().scheduler_running);
    assert!(!health.metrics().scheduler_failed);
    assert_eq!(health.metrics().failures, 0);
}
