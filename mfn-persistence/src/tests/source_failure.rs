//! A verified-source failure must fence both queued and in-flight new writes.
use super::{faults, submit, tempdir};
use crate::{frame::write_group, worker, Journal, JournalConfig, PersistenceError};
use mfn_core::v2::ReceiptState;
use std::{sync::atomic::Ordering, time::Duration};

fn assert_failed(journal: &Journal, receipt: &mfn_core::v2::Receipt) {
    assert_eq!(
        journal.status(receipt.operation_id).unwrap().unwrap().state,
        ReceiptState::Failed
    );
    assert_eq!(journal.committed_sequence().unwrap(), 0);
    assert!(!journal.healthy());
}

#[tokio::test]
async fn source_failure_during_kernel_write_never_reports_positive_commitment() {
    let directory = tempdir();
    let (mut journal, gate, started) = faults::stalled(directory.path());
    let receipt = submit(&journal, "in-flight");
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    journal.storage_failed.store(true, Ordering::Release);
    faults::release(&gate);
    assert_eq!(
        journal
            .await_commit(&receipt, Duration::from_secs(5))
            .await
            .unwrap()
            .state,
        ReceiptState::Failed
    );
    assert_failed(&journal, &receipt);
    assert!(matches!(
        journal.shutdown(Duration::from_secs(5)),
        Err(PersistenceError::WriterFailed)
    ));
}

#[tokio::test]
async fn source_failure_before_write_does_not_call_the_disk_committer() {
    let directory = tempdir();
    let (release, wait) = std::sync::mpsc::sync_channel(0);
    let (mut journal, _) = Journal::open_with_writer(
        directory.path(),
        JournalConfig::default(),
        |_| Ok(()),
        move |files, shared| {
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            worker::run_with_commit(files, &shared, |_, _, _| {
                panic!("known failed source must not write")
            });
        },
    )
    .unwrap();
    let receipt = submit(&journal, "queued");
    journal.storage_failed.store(true, Ordering::Release);
    release.send(()).unwrap();
    assert!(matches!(
        journal.shutdown(Duration::from_secs(5)),
        Err(PersistenceError::WriterFailed)
    ));
    assert_failed(&journal, &receipt);
}

#[tokio::test]
async fn source_failure_after_sync_but_before_reporting_keeps_receipt_failed() {
    let directory = tempdir();
    let (mut journal, _) = Journal::open_with_writer(
        directory.path(),
        JournalConfig::default(),
        |_| Ok(()),
        |files, shared| {
            let failure = std::sync::Arc::clone(&files.failure);
            worker::run_with_commit(files, &shared, move |file, batch, sequence| {
                write_group(file, batch, sequence)?;
                failure.store(true, Ordering::Release);
                Ok(())
            });
        },
    )
    .unwrap();
    let receipt = submit(&journal, "synchronized");
    assert_eq!(
        journal
            .await_commit(&receipt, Duration::from_secs(5))
            .await
            .unwrap()
            .state,
        ReceiptState::Failed
    );
    assert_failed(&journal, &receipt);
    assert!(matches!(
        journal.shutdown(Duration::from_secs(5)),
        Err(PersistenceError::WriterFailed)
    ));
}
