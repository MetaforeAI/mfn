use super::{config, exchange, request, Running};
use mfn_binary_protocol::v2::Status;
use serde_json::json;
use tokio::net::UnixStream;

#[tokio::test]
async fn readiness_tracks_actual_admission_and_scheduler_not_release_certification() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    for (operation, ready) in [
        ("admin.resume_writes", true),
        ("admin.pause_writes", false),
        ("admin.resume_writes", true),
    ] {
        assert_eq!(
            exchange(&mut stream, &request(operation, None, json!({})))
                .await
                .status,
            Status::Ok
        );
        let health = exchange(&mut stream, &request("health.get", None, json!({})))
            .await
            .result
            .unwrap();
        assert_eq!(health["ready"], ready);
        assert_eq!(health["snapshot_scheduler_running"], true);
        assert_eq!(health["runtime_healthy"], true);
    }
    drop(stream);
    server.stop().await;
}
