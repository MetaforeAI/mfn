//! Real abrupt process termination, not only orderly shutdown/reopen.
use super::{open, stop, submit};
use crate::{worker, Journal, JournalConfig};
use mfn_core::v2::ReceiptState;
use serde_json::Value;
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn child(path: &Path, mode: &str) -> OwnedChild {
    OwnedChild(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::crash::crash_child", "--nocapture"])
            .env("MFN_CRASH_CHILD_DIR", path)
            .env("MFN_CRASH_CHILD_MODE", mode)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    )
}

fn wait_ready(path: &Path, child: &mut OwnedChild) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "child exited before its receipt"
        );
        if let Ok(bytes) = std::fs::read(path.join("ready.json")) {
            if let Ok(value) = serde_json::from_slice(&bytes) {
                return value;
            }
        }
        assert!(Instant::now() < deadline, "child receipt deadline");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn crash_after_committed_acknowledgment_restores_the_full_effect() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut child = child(directory.path(), "committed");
    let receipt = wait_ready(directory.path(), &mut child);
    assert_eq!(receipt["state"], "committed");
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let mut effects = Vec::new();
    let (mut journal, report) =
        Journal::open(directory.path(), JournalConfig::default(), |event| {
            effects.push(event.payload.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(report.events_replayed, 1);
    assert_eq!(effects[0]["key"], "crash");
    assert_eq!(effects[0]["metadata"]["tag"], "retained");
    assert_eq!(effects[0]["vector"], serde_json::json!([3.0, 4.0]));
    stop(&mut journal);
}

#[test]
fn crash_after_accepted_acknowledgment_does_not_invent_a_commit() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut child = child(directory.path(), "accepted");
    let receipt = wait_ready(directory.path(), &mut child);
    assert_eq!(receipt["state"], "accepted");
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let (mut journal, report) = Journal::open(directory.path(), JournalConfig::default(), |_| {
        panic!("uncommitted effect")
    })
    .unwrap();
    assert_eq!(report.events_replayed, 0);
    assert_eq!(report.committed_sequence, 0);
    stop(&mut journal);
}

#[tokio::test]
async fn crash_child() {
    let _isolation = super::serial_async().await;
    // Harness entry point only; the two parent tests own and kill this process.
    let Ok(path) = std::env::var("MFN_CRASH_CHILD_DIR") else {
        return;
    };
    let mode = std::env::var("MFN_CRASH_CHILD_MODE").unwrap();
    let journal = if mode == "accepted" {
        Journal::open_with_writer(
            Path::new(&path),
            JournalConfig::default(),
            |_| Ok(()),
            |files, shared| {
                worker::run_with_commit(files, &shared, |_, _, _| loop {
                    std::thread::park();
                });
            },
        )
        .unwrap()
        .0
    } else {
        open(Path::new(&path))
    };
    let receipt = submit(&journal, "crash");
    let receipt = if mode == "committed" {
        journal
            .await_commit(&receipt, Duration::from_secs(5))
            .await
            .unwrap()
    } else {
        receipt
    };
    assert_eq!(
        receipt.state,
        if mode == "committed" {
            ReceiptState::Committed
        } else {
            ReceiptState::Accepted
        }
    );
    std::fs::write(
        Path::new(&path).join("ready.json"),
        serde_json::to_vec(&receipt).unwrap(),
    )
    .unwrap();
    loop {
        std::thread::park();
    }
}
