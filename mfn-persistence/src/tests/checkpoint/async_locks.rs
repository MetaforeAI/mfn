use super::open;
use crate::{
    tests::{stop, submit},
    PersistenceError,
};
use mfn_core::v2::ReceiptState;
use std::{
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

#[tokio::test]
async fn receipt_wait_and_flush_honor_deadlines_without_blocking_the_async_runtime() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (journal, _, _) = open(root.path());
    let receipt = submit(&journal, "actual");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let journal = Arc::new(journal);
    let held = Arc::clone(&journal);
    let (send, ready) = mpsc::sync_channel(0);
    let holder = std::thread::spawn(move || {
        let _guard = held.shared.lock().unwrap();
        send.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
    });
    ready.recv().unwrap();
    let started = Instant::now();
    let current = journal
        .await_commit(&receipt, Duration::from_millis(10))
        .await
        .unwrap();
    assert_eq!(current.operation_id, receipt.operation_id);
    assert_eq!(current.state, ReceiptState::Unknown);
    assert!(matches!(
        journal.flush(Duration::from_millis(10)).await,
        Err(PersistenceError::BarrierTimeout)
    ));
    assert!(started.elapsed() < Duration::from_millis(150));
    holder.join().unwrap();
    assert_eq!(
        journal.status(receipt.operation_id).unwrap().unwrap().state,
        ReceiptState::Committed
    );
    let mut journal = Arc::try_unwrap(journal).ok().unwrap();
    stop(&mut journal);
}

#[test]
fn operation_metrics_and_pause_cannot_wait_past_their_original_deadline() {
    let _isolation = crate::tests::serial();
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    let held = journal.shared.lock().unwrap();
    let deadline = || Instant::now() + Duration::from_millis(5);
    assert!(matches!(
        journal.status_until(mfn_core::v2::OperationId::new(), deadline()),
        Err(PersistenceError::Deadline)
    ));
    assert!(matches!(
        journal.metrics_until(deadline()),
        Err(PersistenceError::Deadline)
    ));
    assert!(matches!(
        journal.pause_writes_until(deadline()),
        Err(PersistenceError::Deadline)
    ));
    assert!(!held.paused);
    drop(held);
    stop(&mut journal);
}
