use super::{directory, exchange, request, Process};
use mfn_binary_protocol::v2::{write_frame, Status};
use mfn_core::v2::Durability;
use serde_json::json;
use std::{io::Read, os::unix::net::UnixStream};

#[test]
fn fixture_correlation_is_valid_without_overriding_committed_default() {
    let value = request("pool.put", Some("a"), json!({"capacity": 10}));
    value.validate(4, mfn_core::current_timestamp()).unwrap();
    assert_eq!(value.request_id, "native-pool-put");
    assert_eq!(value.durability, None);
    assert_eq!(value.durability.unwrap_or_default(), Durability::Committed);
    assert!(value.operation_id.is_some());
}

#[test]
fn malformed_correlation_closes_only_its_peer_and_never_admits_a_mutation() {
    let root = directory();
    let mut owner = Process::start(root.path(), None);
    for id in [
        "".into(),
        "bad.id".into(),
        "bad id".into(),
        "λ".into(),
        "x".repeat(129),
    ] {
        let mut peer = owner.connect(root.path());
        let mut put = request("pool.put", Some("unadmitted"), json!({"capacity": 10}));
        put.request_id = id;
        write_frame(&mut peer, &put).unwrap();
        assert_closed(&mut peer);
        let mut valid = owner.connect(root.path());
        assert_healthy(&mut valid);
        let absent = exchange(
            &mut valid,
            &request("pool.get", Some("unadmitted"), json!({})),
        );
        assert_eq!(absent.status, Status::Error);
        assert_eq!(absent.error.unwrap().code, "not_found");
    }
    owner.signal(libc::SIGTERM);
    owner.join(true);
    assert!(!root.path().join("run/layer4.sock").exists());
}

fn assert_closed(stream: &mut UnixStream) {
    match stream.read(&mut [0_u8; 1]) {
        Ok(0) => (),
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => (),
        other => panic!("unrespondable peer was not closed without a response: {other:?}"),
    }
}

fn assert_healthy(stream: &mut UnixStream) {
    assert_eq!(
        exchange(stream, &request("ping", None, json!({}))).status,
        Status::Ok
    );
    let health = exchange(stream, &request("health.get", None, json!({})));
    assert_eq!(health.status, Status::Ok);
    let health = health.result.unwrap();
    for name in [
        "ready",
        "writer_healthy",
        "recovery_complete",
        "runtime_healthy",
        "snapshot_healthy",
    ] {
        assert_eq!(health[name], true, "{name}");
    }
    assert_eq!(health["internal_connection_failures"], 0);
    assert_eq!(health["readiness_blockers"], json!([]));
}
