use super::{apply, checkpoint, open};
use crate::{
    tests::{stop, submit},
    Journal, JournalConfig, PersistenceError,
};
use std::{
    sync::{mpsc, Arc},
    time::Duration,
};

#[tokio::test]
async fn pending_admission_is_not_a_checkpoint_source() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (send, receive) = mpsc::sync_channel(0);
    let (mut journal, _) = Journal::open_with_writer(
        root.path(),
        JournalConfig::default(),
        |_| Ok(()),
        move |files, shared| {
            receive.recv().unwrap();
            crate::worker::run(files, &shared);
        },
    )
    .unwrap();
    let pending = submit(&journal, "not_committed_yet");
    let manifest = checkpoint(&journal, root.path());
    assert_eq!(manifest.body.snapshot.unwrap().covered_sequence, 0);
    assert_eq!(journal.committed_sequence().unwrap(), 0);
    send.send(()).unwrap();
    journal
        .await_commit(&pending, Duration::from_secs(5))
        .await
        .unwrap();
    stop(&mut journal);
    let (mut journal, rows, report) = open(root.path());
    assert_eq!(report.checkpoint_sequence, 0);
    assert_eq!(report.events_replayed, 1);
    assert!(rows.contains_key("not_committed_yet"));
    stop(&mut journal);
}

#[tokio::test]
async fn one_engine_wide_job_excludes_other_owners_without_holding_hot_state() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let owner_a = root.path().join("a");
    let owner_b = root.path().join("b");
    let (first, _, _) = open(&owner_a);
    let (mut second, _, _) = open(&owner_b);
    submit(&first, "one");
    first.flush(Duration::from_secs(5)).await.unwrap();
    let engine_root = root.path().to_owned();
    let first = Arc::new(first);
    let work = Arc::clone(&first);
    let (entered, ready) = mpsc::sync_channel(0);
    let (release, resume) = mpsc::sync_channel(0);
    let job = std::thread::spawn(move || {
        work.checkpoint(&engine_root, |txn, event| {
            entered.send(()).unwrap();
            resume.recv().unwrap();
            apply(txn, event)
        })
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(
        second.checkpoint(root.path(), apply),
        Err(PersistenceError::SnapshotBusy)
    ));
    let receipt = submit(&first, "writes_continue");
    first
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
    release.send(()).unwrap();
    assert!(job.join().unwrap().is_ok());
    let mut first = Arc::try_unwrap(first).ok().unwrap();
    stop(&mut first);
    stop(&mut second);
    let (mut first, rows, report) = open(&owner_a);
    assert_eq!(rows.len(), 2);
    assert_eq!(report.checkpoint_sequence, 1);
    assert_eq!(report.events_replayed, 1);
    stop(&mut first);
}
