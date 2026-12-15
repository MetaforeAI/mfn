mod correlation;

use mfn_binary_protocol::v2::{read_frame, write_frame, Request, Response};
use mfn_core::v2::{Operation, OperationId};
use serde_json::Value;
use std::{
    fs::OpenOptions,
    io::Write,
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        net::UnixStream,
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub fn directory() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut token = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.path().join("token"))
        .unwrap();
    token
        .write_all(b"component-native-qualification-token-0123456789")
        .unwrap();
    root
}

pub fn request(operation: &str, pool: Option<&str>, payload: Value) -> Request {
    Request {
        version: 2,
        request_id: format!("native-{}", operation.replace('.', "-")),
        operation: operation.into(),
        pool_id: pool.map(str::to_owned),
        payload,
        timeout_ms: Some(5000),
        operation_id: Operation::lookup(operation)
            .unwrap()
            .mutation
            .then(OperationId::new),
        durability: None,
    }
}

/// An `internal.experience.observe` in pool "a" of chat session "s", now.
pub fn experience(arrived: &[&str], previous: &[&str]) -> Request {
    let payload = serde_json::json!({"occurred_at_us": mfn_core::current_timestamp(),
        "session": {"kind": "chat", "id": "s"}, "arrived": arrived, "previous": previous, "fired": []});
    Request {
        version: 2,
        request_id: "native-experience".into(),
        operation: "internal.experience.observe".into(),
        pool_id: Some("a".into()),
        payload,
        timeout_ms: Some(5000),
        operation_id: Some(OperationId::new()),
        durability: None,
    }
}

/// The successors of `memory`, pool-wide, as the raw `internal.context.activate` result.
pub fn successors(stream: &mut UnixStream, memory: &str) -> Value {
    let mut read = request("pool.get", Some("a"), Value::Null);
    read.operation = "internal.context.activate".into();
    read.payload = serde_json::json!({"session": {"kind": "chat", "id": "reader"}, "now_us": 1, "top_k": 8,
        "active": [{"memory_id": memory, "weight": 1.0}]});
    exchange(stream, &read).result.unwrap()["successors"].clone()
}

pub fn exchange(stream: &mut UnixStream, request: &Request) -> Response {
    write_frame(stream, request).unwrap();
    let response: Response = read_frame(stream).unwrap();
    response.validate_for(&request.request_id).unwrap();
    response
}

pub struct Process {
    pub child: Child,
}

impl Process {
    pub fn start(root: &Path, file_limit: Option<u64>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_layer4_socket_server"));
        command
            .env_clear()
            .env("MFN_DATA_DIR", root.join("data"))
            .env("MFN_RUNTIME_DIR", root.join("run"))
            .env("MFN_AUTH_TOKEN_FILE", root.join("token"))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(limit) = file_limit {
            limited(&mut command, limit);
        }
        Self {
            child: command.spawn().unwrap(),
        }
    }

    pub fn connect(&mut self, root: &Path) -> UnixStream {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                self.child.try_wait().unwrap().is_none(),
                "native owner exited during startup"
            );
            if let Ok(stream) = UnixStream::connect(root.join("run/layer4.sock")) {
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                return stream;
            }
            assert!(
                Instant::now() < deadline,
                "native owner startup exceeded deadline"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn signal(&self, signal: libc::c_int) {
        // SAFETY: this live owned Child's PID is used before any reap/reuse.
        assert_eq!(
            unsafe { libc::kill(self.child.id() as libc::pid_t, signal) },
            0
        );
    }
}

impl Process {
    pub fn join(&mut self, clean: bool) {
        let deadline = Instant::now() + Duration::from_secs(35);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert_eq!(status.success(), clean);
                return;
            }
            assert!(
                Instant::now() < deadline,
                "native owner shutdown exceeded deadline"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn limited(command: &mut Command, limit: u64) {
    // SAFETY: pre_exec calls only async-signal-safe libc operations, no allocation
    // or Rust mutexes. The limit belongs to this owned child, never the test host.
    unsafe {
        command.pre_exec(move || {
            let bound = libc::rlimit {
                rlim_cur: limit,
                rlim_max: limit,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &bound) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            Ok(())
        });
    }
}
