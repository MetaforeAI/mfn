use super::{activate, config, exchange, experience, request, Running};
use mfn_binary_protocol::v2::{Request, Status};
use serde_json::{json, Value};
use tokio::net::UnixStream;

#[tokio::test]
async fn an_experience_answers_applied_and_skipped_and_a_retry_answers_the_same() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let socket = config.layer_socket_path(4).unwrap();
    let mut stream = UnixStream::connect(&socket).await.unwrap();
    let pool = request("pool.put", Some("a"), json!({"capacity": 10}));
    assert_eq!(exchange(&mut stream, &pool).await.status, Status::Committed);
    let observe = experience("s", &["41", "42"], &["40"]);
    let first = exchange(&mut stream, &observe).await;
    assert_eq!(first.status, Status::Committed);
    let want = json!({"applied": 2, "skipped": [], "sequence": first.receipts[0].sequence});
    assert_eq!(first.result, Some(want));
    assert_eq!(Some(first.receipts[0].operation_id), observe.operation_id);
    let retry = exchange(&mut stream, &observe).await;
    assert_eq!(
        (retry.status, &retry.receipts),
        (Status::Committed, &first.receipts)
    );
    assert_eq!(retry.result, first.result);
    let stats = stats(&mut stream).await;
    assert_eq!(
        (&stats["rows"], &stats["transitions"]),
        (&json!(2), &json!(2))
    );
    let read = activate(
        json!({"session": {"kind": "chat", "id": "reader"}, "now_us": 1, "top_k": 8,
        "active": [{"memory_id": "40", "weight": 1.0}]}),
    );
    let before = exchange(&mut stream, &read).await.result.unwrap();
    assert_eq!(before["successors"][0]["memory_id"], "41");
    let snapshot = exchange(&mut stream, &request("admin.snapshot", None, json!({}))).await;
    assert_eq!(snapshot.status, Status::Ok, "{:?}", snapshot.error);
    let (read_tail, tail_before) = tail(&mut stream).await;
    drop(stream);
    server.stop().await;
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(&socket).await.unwrap();
    assert_eq!(exchange(&mut stream, &read).await.result.unwrap(), before);
    assert_eq!(
        exchange(&mut stream, &read_tail).await.result.unwrap(),
        tail_before
    );
    assert_eq!(
        exchange(&mut stream, &observe).await.receipts,
        first.receipts
    );
    drop(stream);
    server.stop().await;
}

async fn stats(stream: &mut UnixStream) -> Value {
    let stats = exchange(stream, &request("stats.get", None, json!({}))).await;
    stats.result.unwrap()
}

/// Experiences after the snapshot, in another session, and that session's answer (44
/// after 43, so that 42 -> 43 is past t's context).
async fn tail(stream: &mut UnixStream) -> (Request, Value) {
    for (memory, previous) in [("43", "42"), ("44", "43")] {
        let tail = exchange(stream, &experience("t", &[memory], &[previous])).await;
        assert_eq!(tail.status, Status::Committed);
    }
    let read_tail = activate(json!({"session": {"kind": "chat", "id": "t"}, "now_us": 1,
        "top_k": 8, "active": [{"memory_id": "42", "weight": 1.0}]}));
    let tail_before = exchange(stream, &read_tail).await.result.unwrap();
    assert_eq!(tail_before["successors"][0]["memory_id"], "43");
    assert_eq!(
        tail_before["transitions_examined"], 1,
        "the pool's transition entry"
    );
    (read_tail, tail_before)
}

#[tokio::test]
async fn unknown_fields_content_and_a_missing_operation_id_are_refused_before_admission() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    let pool = request("pool.put", Some("a"), json!({"capacity": 10}));
    assert_eq!(exchange(&mut stream, &pool).await.status, Status::Committed);
    let mut content = experience("s", &["1"], &[]);
    content.payload["content"] = json!("a label");
    let mut unknown = experience("s", &["1"], &[]);
    unknown.payload["labels"] = json!([]);
    let mut bad_subject = experience("s", &["1"], &[]);
    bad_subject.payload["subjects"] = json!([{"memory_id": "1", "subject_ids": ["99"]}]);
    let mut nameless = experience("s", &["1"], &[]);
    nameless.operation_id = None;
    let mut ahead = experience("s", &["1"], &[]);
    ahead.payload["occurred_at_us"] = json!(mfn_core::current_timestamp() + 301_000_000);
    let mut empty = experience("s", &[], &[]);
    empty.payload["arrived"] = json!([]);
    for refused in [content, unknown, bad_subject, nameless, ahead, empty] {
        let response = exchange(&mut stream, &refused).await;
        assert_eq!(response.status, Status::Error);
        assert_eq!(response.error.unwrap().code, "invalid_request");
        assert!(response.receipts.is_empty());
    }
    assert_eq!(stats(&mut stream).await["rows"], 0);
    drop(stream);
    server.stop().await;
}
