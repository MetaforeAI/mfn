use super::{config, exchange, request, Running};
use mfn_binary_protocol::v2::{encode_frame, read_frame_async, Response, Status};
use mfn_core::v2::MAX_FRAME_BYTES;
use serde_json::json;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

#[tokio::test]
async fn fragmented_and_coalesced_native_frames_keep_correlation() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let path = config.layer_socket_path(2).unwrap();
    let mut stream = UnixStream::connect(&path).await.unwrap();
    let first = request("ping", None, json!({}));
    let mut second = first.clone();
    second.request_id = "second".into();
    let frame = encode_frame(&first).unwrap();
    for byte in frame {
        stream.write_all(&[byte]).await.unwrap();
    }
    let response: Response = read_frame_async(&mut stream).await.unwrap();
    response.validate_for(&first.request_id).unwrap();
    let frames = [
        encode_frame(&first).unwrap(),
        encode_frame(&second).unwrap(),
    ]
    .concat();
    stream.write_all(&frames).await.unwrap();
    let a: Response = read_frame_async(&mut stream).await.unwrap();
    let b: Response = read_frame_async(&mut stream).await.unwrap();
    a.validate_for(&first.request_id).unwrap();
    b.validate_for(&second.request_id).unwrap();
    server.stop().await;
    assert!(!path.exists());
}

#[tokio::test]
async fn malformed_oversized_duplicate_and_legacy_frames_fail_closed_per_connection() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let path = config.layer_socket_path(2).unwrap();
    let duplicate =
        br#"{"version":2,"version":2,"request_id":"bad","operation":"ping","payload":{}}"#;
    let frames = vec![
        ((MAX_FRAME_BYTES + 1) as u32).to_le_bytes().to_vec(),
        0_u32.to_le_bytes().to_vec(),
        [
            duplicate.len().to_le_bytes()[..4].to_vec(),
            duplicate.to_vec(),
        ]
        .concat(),
        br#"{"legacy":true}"#.to_vec(),
        {
            let legacy = br#"{"type":"Ping","request_id":"old"}"#;
            [(legacy.len() as u32).to_le_bytes().as_slice(), legacy].concat()
        },
    ];
    for bytes in frames {
        let mut stream = UnixStream::connect(&path).await.unwrap();
        stream.write_all(&bytes).await.unwrap();
        let read = tokio::time::timeout(Duration::from_secs(2), stream.read_u8())
            .await
            .unwrap();
        assert!(read.is_err());
    }
    let mut stream = UnixStream::connect(&path).await.unwrap();
    assert_eq!(
        exchange(&mut stream, &request("ping", None, json!({})))
            .await
            .status,
        Status::Ok
    );
    server.stop().await;
}

#[tokio::test]
async fn excess_connections_are_rejected_without_an_unbounded_wait_queue() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let path = config.layer_socket_path(2).unwrap();
    let mut clients = vec![];
    for _ in 0..16 {
        let mut stream = UnixStream::connect(&path).await.unwrap();
        assert_eq!(
            exchange(&mut stream, &request("ping", None, json!({})))
                .await
                .status,
            Status::Ok
        );
        clients.push(stream);
    }
    let mut overflow = UnixStream::connect(&path).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), overflow.read_u8())
            .await
            .unwrap()
            .is_err()
    );
    server.stop().await;
    assert!(!path.exists());
    drop(clients);
}

#[tokio::test]
async fn accepted_mutations_are_drained_before_clean_native_shutdown() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let path = config.layer_socket_path(2).unwrap();
    let mut stream = UnixStream::connect(&path).await.unwrap();
    let mut put = request("pool.put", Some("pending"), json!({"capacity": 3}));
    put.durability = Some(mfn_core::v2::Durability::Accepted);
    let receipt = exchange(&mut stream, &put).await.receipts.remove(0);
    server.stop().await;
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(&path).await.unwrap();
    let get = request(
        "operation.get",
        None,
        json!({"operation_id": put.operation_id}),
    );
    let restored = exchange(&mut stream, &get).await.receipts.remove(0);
    assert_eq!(receipt.sequence, restored.sequence);
    assert_eq!(restored.state, mfn_core::v2::ReceiptState::Committed);
    let get = request("pool.get", Some("pending"), json!({}));
    assert_eq!(
        exchange(&mut stream, &get).await.result.unwrap()["capacity"],
        3
    );
    server.stop().await;
}

#[tokio::test]
async fn receipt_time_counts_toward_the_request_deadline_before_admission() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(2).unwrap())
        .await
        .unwrap();
    let mut put = request("pool.put", Some("too-late"), json!({"capacity": 1}));
    put.timeout_ms = Some(1);
    let frame = encode_frame(&put).unwrap();
    stream.write_all(&frame[..4]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(25)).await;
    stream.write_all(&frame[4..]).await.unwrap();
    let response: Response = read_frame_async(&mut stream).await.unwrap();
    assert_eq!(response.error.unwrap().code, "deadline");
    let get = request("pool.get", Some("too-late"), json!({}));
    assert_eq!(
        exchange(&mut stream, &get).await.error.unwrap().code,
        "not_found"
    );
    server.stop().await;
}

#[tokio::test]
async fn an_incomplete_prefix_cannot_hold_a_connection_forever() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(2).unwrap())
        .await
        .unwrap();
    stream.write_all(&[1]).await.unwrap();
    let result = tokio::time::timeout(Duration::from_secs(6), stream.read_u8())
        .await
        .unwrap();
    assert!(result.is_err());
    server.stop().await;
}
