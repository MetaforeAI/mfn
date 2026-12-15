mod correlation;

use mfn_binary_protocol::v2::{read_frame, write_frame, Request, Response};
use mfn_core::v2::{Operation, OperationId};
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    io::Write,
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

pub struct Environment {
    pub root: tempfile::TempDir,
    pub socket: PathBuf,
}
pub struct OwnedChild {
    value: Option<Child>,
}

impl Environment {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut token = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.path().join("token"))
            .unwrap();
        token
            .write_all(b"test-private-token-012345678901234567890\n")
            .unwrap();
        Self {
            socket: root.path().join("run/layer5.sock"),
            root,
        }
    }
}

impl Environment {
    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_layer5_socket_server"));
        for (key, _) in std::env::vars().filter(|(key, _)| key.starts_with("MFN_")) {
            command.env_remove(key);
        }
        command
            .env("MFN_DATA_DIR", self.root.path().join("data"))
            .env("MFN_RUNTIME_DIR", self.root.path().join("run"))
            .env("MFN_AUTH_TOKEN_FILE", self.root.path().join("token"))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }
}

impl Environment {
    pub fn start(&self) -> OwnedChild {
        self.start_command(self.command())
    }

    pub fn start_command(&self, mut command: Command) -> OwnedChild {
        let mut child = OwnedChild {
            value: Some(command.spawn().unwrap()),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            assert!(
                child.value.as_mut().unwrap().try_wait().unwrap().is_none(),
                "PSR exited during startup"
            );
            if UnixStream::connect(&self.socket).is_ok() {
                return child;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("PSR did not accept before startup deadline");
    }
}

impl OwnedChild {
    pub fn stop(mut self, signal: i32) -> ExitStatus {
        let mut child = self.value.take().unwrap();
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        // SAFETY: unreaped owned child retains its PID until wait, no process scans.
        assert_eq!(unsafe { libc::kill(child.id() as i32, signal) }, 0);
        let deadline = Instant::now() + Duration::from_secs(35);
        while Instant::now() < deadline {
            if let Some(status) = child.try_wait().unwrap() {
                return status;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("PSR shutdown exceeded 35 seconds");
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.value.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn exchange(path: &Path, operation: &str, pool: Option<&str>, payload: Value) -> Response {
    let request = Request {
        version: 2,
        request_id: "native-psr".into(),
        operation: operation.into(),
        pool_id: pool.map(str::to_owned),
        payload,
        timeout_ms: Some(5000),
        operation_id: Operation::lookup(operation)
            .map_or(operation == "internal.shape.observe", |found| {
                found.mutation
            })
            .then(OperationId::new),
        durability: None,
    };
    let mut stream = UnixStream::connect(path).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    write_frame(&mut stream, &request).unwrap();
    let response: Response = read_frame(&mut stream).unwrap();
    response.validate_for(&request.request_id).unwrap();
    response
}

/// Format-5 square observation (`0->1->2->3` with `0-3` together).
pub fn square_observe() -> Value {
    json!({
        "occurred_at_us": 1_792_200_000_000_001u64,
        "node_count": 4,
        "edges": [
            {"from": 0, "to": 1, "kind": "then"},
            {"from": 1, "to": 2, "kind": "then"},
            {"from": 2, "to": 3, "kind": "then"},
            {"from": 0, "to": 3, "kind": "together"}
        ],
        "extends": 1
    })
}

/// Format-5 completion query comparing a square candidate (0) and a zig-zag candidate (1).
pub fn square_complete() -> Value {
    json!({
        "context_count": 3,
        "candidate_count": 2,
        "edges": [
            {"from": 0, "to": 1, "kind": "then"},
            {"from": 1, "to": 2, "kind": "then"},
            {"from": 2, "to": 3, "kind": "then"},
            {"from": 0, "to": 3, "kind": "together"},
            {"from": 2, "to": 4, "kind": "then"}
        ],
        "top_k": 8
    })
}

/// Large valid Format-5 observation (12 nodes, 20 edges) for journal fault testing.
pub fn wide_observe() -> Value {
    let edges: Vec<Value> = (0..10)
        .flat_map(|i| {
            [
                json!({"from": i, "to": i + 1, "kind": "then"}),
                json!({"from": i, "to": i + 2, "kind": "together"}),
            ]
        })
        .collect();
    json!({
        "occurred_at_us": 1_792_200_000_000_001u64,
        "node_count": 12,
        "edges": edges,
        "extends": 4
    })
}
