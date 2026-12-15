use super::open;
use crate::{tests::stop, PersistenceError};
use std::time::{Duration, Instant};

#[test]
fn held_writer_cannot_admit_a_late_checkpoint_or_lease() {
    let _isolation = crate::tests::serial();
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    let before = crate::manifest::load(root.path()).unwrap();
    let held = journal.disk.lock().unwrap();
    let deadline = Instant::now() + Duration::from_millis(10);
    assert!(matches!(
        journal.checkpoint_until(root.path(), deadline, super::apply),
        Err(PersistenceError::Deadline)
    ));
    let deadline = Instant::now() + Duration::from_millis(10);
    assert!(matches!(
        journal.pin_checkpoint_until(uuid::Uuid::new_v4(), deadline),
        Err(PersistenceError::Deadline)
    ));
    drop(held);
    assert_eq!(crate::manifest::load(root.path()).unwrap(), before);
    assert!(!root.path().join("pins").exists());
    stop(&mut journal);
}

#[test]
fn expired_snapshot_preparation_does_not_replace_the_last_manifest() {
    let _isolation = crate::tests::serial();
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    crate::tests::submit(&journal, "committed");
    // Consuming shutdown first drains the event, then reopen for reconstruction.
    stop(&mut journal);
    let (mut journal, _, _) = open(root.path());
    let deadline = Instant::now() + Duration::from_millis(50);
    let result = journal.checkpoint_until(root.path(), deadline, |txn, event| {
        std::thread::sleep(Duration::from_millis(60));
        super::apply(txn, event)
    });
    assert!(matches!(result, Err(PersistenceError::Deadline)));
    assert!(crate::manifest::load(root.path())
        .unwrap()
        .body
        .snapshot
        .is_none());
    stop(&mut journal);
    let (mut journal, rows, report) = open(root.path());
    assert!(rows.contains_key("committed"));
    assert_eq!(report.committed_sequence, 1);
    stop(&mut journal);
}
