use super::{stop, submit};
use crate::{frame::write_group, worker, Journal, JournalConfig, PersistenceError};
use mfn_core::v2::{OperationId, ReceiptState};
use serde_json::json;
use std::{
    sync::{mpsc, Arc, Condvar, Mutex},
    time::Duration,
};

type Gate = Arc<(Mutex<bool>, Condvar)>;

pub(super) fn stalled(path: &std::path::Path) -> (Journal, Gate, mpsc::Receiver<()>) {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let worker_gate = Arc::clone(&gate);
    let (started, receiver) = mpsc::sync_channel(1);
    let config = JournalConfig {
        max_events: 2,
        batch_events: 1,
        ..JournalConfig::default()
    };
    let (journal, _) = Journal::open_with_writer(
        path,
        config,
        |_| Ok(()),
        move |files, shared| {
            worker::run_with_commit(files, &shared, move |file, batch, sequence| {
                let _ = started.try_send(());
                let (lock, wake) = &*worker_gate;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = wake.wait(released).unwrap();
                }
                write_group(file, batch, sequence)
            });
        },
    )
    .unwrap();
    (journal, gate, receiver)
}

pub(super) fn release(gate: &Gate) {
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
}

#[tokio::test]
async fn disk_stall_keeps_admission_bounded_and_timeout_does_not_cancel() {
    let _isolation = super::serial_async().await;
    let directory = super::tempdir();
    let (mut journal, gate, started) = stalled(directory.path());
    let first = submit(&journal, "one");
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    submit(&journal, "two");
    let applied = std::cell::Cell::new(false);
    assert!(matches!(
        journal.admit(OperationId::new(), &json!({}), json!({}), |_| applied
            .set(true)),
        Err(PersistenceError::Capacity)
    ));
    assert!(!applied.get());
    let pending = journal
        .await_commit(&first, Duration::from_millis(1))
        .await
        .unwrap();
    assert_eq!(pending.state, ReceiptState::Accepted);
    assert_eq!(
        journal.status(first.operation_id).unwrap().unwrap().state,
        ReceiptState::Accepted
    );
    release(&gate);
    assert_eq!(
        journal
            .await_commit(&first, Duration::from_secs(5))
            .await
            .unwrap()
            .state,
        ReceiptState::Committed
    );
    stop(&mut journal);
}

#[test]
fn shutdown_deadline_is_failure_and_the_lock_remains_owned() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let (mut journal, gate, started) = stalled(directory.path());
    submit(&journal, "pending");
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(
        journal.shutdown(Duration::from_millis(1)),
        Err(PersistenceError::ShutdownTimeout)
    ));
    assert!(!journal.healthy());
    assert!(matches!(
        Journal::open(directory.path(), JournalConfig::default(), |_| Ok(())),
        Err(PersistenceError::Locked)
    ));
    release(&gate);
    stop(&mut journal);
}

#[tokio::test]
async fn writer_failure_never_advances_commit_and_blocks_new_mutations() {
    let _isolation = super::serial_async().await;
    let directory = super::tempdir();
    let (mut journal, _) = Journal::open_with_writer(
        directory.path(),
        JournalConfig::default(),
        |_| Ok(()),
        |files, shared| {
            worker::run_with_commit(files, &shared, |_, _, _| {
                Err(std::io::Error::other("injected disk full").into())
            });
        },
    )
    .unwrap();
    let receipt = submit(&journal, "failure");
    assert_eq!(
        journal
            .await_commit(&receipt, Duration::from_secs(5))
            .await
            .unwrap()
            .state,
        ReceiptState::Failed
    );
    assert_eq!(journal.committed_sequence().unwrap(), 0);
    assert!(!journal.healthy());
    assert!(matches!(
        journal.admit(OperationId::new(), &json!({}), json!({}), |_| {}),
        Err(PersistenceError::WriterFailed)
    ));
    assert!(matches!(
        journal.shutdown(Duration::from_secs(5)),
        Err(PersistenceError::WriterFailed)
    ));
}

#[test]
fn byte_budget_and_receipt_ledger_have_independent_hard_bounds() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let config = JournalConfig {
        max_bytes: 10,
        ..JournalConfig::default()
    };
    let (mut journal, _) = Journal::open(directory.path(), config, |_| Ok(())).unwrap();
    assert!(matches!(
        journal.admit(OperationId::new(), &json!({}), json!({}), |_| panic!(
            "must not apply"
        )),
        Err(PersistenceError::Capacity)
    ));
    stop(&mut journal);
    let directory = super::tempdir();
    let config = JournalConfig {
        max_receipts: 1,
        ..JournalConfig::default()
    };
    let (mut journal, _) = Journal::open(directory.path(), config, |_| Ok(())).unwrap();
    submit(&journal, "first");
    assert!(matches!(
        journal.admit(OperationId::new(), &json!({}), json!({}), |_| panic!(
            "must not apply"
        )),
        Err(PersistenceError::Capacity)
    ));
    stop(&mut journal);
}
