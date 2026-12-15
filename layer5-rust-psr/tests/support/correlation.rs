use super::{exchange, Environment};
use mfn_binary_protocol::v2::{write_frame, Request, Status};
use mfn_core::v2::OperationId;
use serde_json::json;
use std::{io::Read, os::unix::net::UnixStream, time::Duration};

#[test]
fn malformed_correlation_closes_only_its_peer_and_never_admits_a_mutation() {
    let environment = Environment::new();
    let owner = environment.start();
    for id in [
        "".into(),
        "bad.id".into(),
        "bad id".into(),
        "λ".into(),
        "x".repeat(129),
    ] {
        let mut peer = UnixStream::connect(&environment.socket).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let request = Request {
            version: 2,
            request_id: id,
            operation: "pool.put".into(),
            pool_id: Some("unadmitted".into()),
            payload: json!({"capacity": 10}),
            timeout_ms: Some(5000),
            operation_id: Some(OperationId::new()),
            durability: None,
        };
        write_frame(&mut peer, &request).unwrap();
        assert_closed(&mut peer);
        assert_healthy(&environment);
        let absent = exchange(
            &environment.socket,
            "pool.get",
            Some("unadmitted"),
            json!({}),
        );
        assert_eq!(absent.status, Status::Error);
        assert_eq!(absent.error.unwrap().code, "not_found");
    }
    assert!(owner.stop(libc::SIGTERM).success());
    assert!(!environment.socket.exists());
}

fn assert_closed(stream: &mut UnixStream) {
    match stream.read(&mut [0_u8; 1]) {
        Ok(0) => (),
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => (),
        other => panic!("unrespondable peer was not closed without a response: {other:?}"),
    }
}

fn assert_healthy(environment: &Environment) {
    assert_eq!(
        exchange(&environment.socket, "ping", None, json!({})).status,
        Status::Ok
    );
    let health = exchange(&environment.socket, "health.get", None, json!({}));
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
