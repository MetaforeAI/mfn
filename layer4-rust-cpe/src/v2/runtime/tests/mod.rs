mod activate;
mod conditional;
mod deadlines;
mod dispatch;
mod experience;
mod filesystem;
mod health;
mod pins;
mod sockets;

use super::NativeServer;
use mfn_binary_protocol::v2::{read_frame_async, write_frame_async, Request, Response};
use mfn_core::v2::{Operation, OperationId, RuntimeConfig};
use serde_json::Value;
use std::{fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt};
use tokio::{net::UnixStream, sync::oneshot, task::JoinHandle};

fn config(root: &std::path::Path) -> RuntimeConfig {
    let token = root.join("token");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&token)
        .unwrap();
    file.write_all(b"test-token-not-a-real-secret-0123456789\n")
        .unwrap();
    RuntimeConfig {
        data_dir: root.join("data"),
        runtime_dir: root.join("run"),
        auth_token_file: token,
        api_bind: "127.0.0.1".parse().unwrap(),
        api_port: 8080,
        cors_origins: vec![],
        control_checkpoint_deadline: mfn_core::v2::DEFAULT_CONTROL_CHECKPOINT_DEADLINE,
        embedders_file: None,
        dsr_mapping: mfn_core::v2::DsrMapping::Grown,
        dsr_mapping_mismatch: mfn_core::v2::DsrMappingMismatch::Refuse,
        topology_mode: mfn_core::v2::TopologyMode::Standalone,
        tls_cert_file: None,
        tls_key_file: None,
        tls_ca_file: None,
        tls_crl_file: None,
        peers_file: None,
        peer_max_inflight: mfn_core::v2::DEFAULT_PEER_MAX_INFLIGHT,
        allow_remote_embedders: false,
    }
}

fn request(operation: &str, pool: Option<&str>, payload: Value) -> Request {
    Request {
        version: 2,
        request_id: "test-request".into(),
        operation: operation.into(),
        pool_id: pool.map(str::to_owned),
        payload,
        timeout_ms: None,
        operation_id: Operation::lookup(operation)
            .unwrap()
            .mutation
            .then(OperationId::new),
        durability: None,
    }
}

/// An `internal.experience.observe` in pool "a" of chat session `session`, now.
fn experience(session: &str, arrived: &[&str], previous: &[&str]) -> Request {
    let payload = serde_json::json!({"occurred_at_us": mfn_core::current_timestamp(),
        "session": {"kind": "chat", "id": session}, "arrived": arrived, "previous": previous,
        "fired": []});
    Request {
        version: 2,
        request_id: "experience".into(),
        operation: "internal.experience.observe".into(),
        pool_id: Some("a".into()),
        payload,
        timeout_ms: None,
        operation_id: Some(OperationId::new()),
        durability: None,
    }
}

/// An `internal.context.activate` read in pool "a".
fn activate(payload: Value) -> Request {
    let mut read = request("pool.get", Some("a"), payload);
    read.operation = "internal.context.activate".into();
    read
}

async fn exchange(stream: &mut UnixStream, request: &Request) -> Response {
    write_frame_async(stream, request).await.unwrap();
    let response: Response = read_frame_async(stream).await.unwrap();
    response.validate_for(&request.request_id).unwrap();
    response
}

struct Running {
    signal: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<anyhow::Result<()>>>,
}

impl Running {
    fn start(config: &RuntimeConfig) -> Self {
        let server = NativeServer::bind(config).unwrap();
        let (signal, stop) = oneshot::channel();
        let task = tokio::spawn(server.serve(async {
            let _ = stop.await;
        }));
        Self {
            signal: Some(signal),
            task: Some(task),
        }
    }
    async fn stop(mut self) {
        self.signal.take().unwrap().send(()).unwrap();
        self.task.take().unwrap().await.unwrap().unwrap();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(signal) = self.signal.take() {
            let _ = signal.send(());
        }
    }
}
