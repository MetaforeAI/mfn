use super::{config, exchange, request, Running};
use mfn_binary_protocol::v2::Status;
use serde_json::json;
use tokio::net::UnixStream;

#[tokio::test]
async fn native_pin_retry_restart_and_release_preserve_one_exact_backup_boundary() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let socket = config.layer_socket_path(2).unwrap();
    let mut stream = UnixStream::connect(&socket).await.unwrap();
    let put = request("pool.put", Some("a"), json!({"capacity": 1}));
    assert_eq!(exchange(&mut stream, &put).await.status, Status::Committed);
    let payload = json!({"lease_id": uuid::Uuid::new_v4().to_string()});
    let pin = request("admin.checkpoint.pin", None, payload.clone());
    let original = exchange(&mut stream, &pin).await;
    assert_eq!(original.status, Status::Ok);
    assert_eq!(original.result.as_ref().unwrap()["boundary"]["sequence"], 1);
    assert_eq!(exchange(&mut stream, &pin).await.result, original.result);
    drop(stream);
    server.stop().await;
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(socket).await.unwrap();
    assert_eq!(exchange(&mut stream, &pin).await.result, original.result);
    let release = request("admin.checkpoint.release", None, payload);
    assert_eq!(exchange(&mut stream, &release).await.status, Status::Ok);
    assert_eq!(exchange(&mut stream, &release).await.status, Status::Ok);
    let invalid = request(
        "admin.checkpoint.pin",
        None,
        json!({"lease_id": "00000000-0000-0000-0000-000000000000"}),
    );
    assert_eq!(
        exchange(&mut stream, &invalid).await.error.unwrap().code,
        "invalid_request"
    );
    drop(stream);
    server.stop().await;
}
