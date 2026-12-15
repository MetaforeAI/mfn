//! Authored regressions; execution is reserved for the consolidated campaign.
mod bounds;
mod concurrency;
mod corruption;
mod failure;
mod publication;
mod recovery;
use crate::{checkpoint::CheckpointTxn, Event, Journal, JournalConfig, PersistenceError};
use mfn_core::v2::OperationId;
use serde_json::json;
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn directory() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    root
}
fn open(path: &Path) -> Journal {
    Journal::open_state(path, JournalConfig::default(), |_| Ok(()))
        .unwrap()
        .0
}
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}
fn stop(journal: &mut Journal) {
    journal.shutdown(Duration::from_secs(5)).unwrap();
}
fn apply(txn: &mut CheckpointTxn<'_>, event: &Event) -> crate::Result<()> {
    let key = event.payload["key"].as_str().unwrap().as_bytes();
    if event.payload["deleted"] == true {
        txn.delete(key)
    } else {
        txn.put(key, event.payload["value"].as_str().unwrap().as_bytes())
    }
}
async fn put(journal: &Journal, key: &str, value: &str) {
    let payload = json!({"key": key, "value": value});
    let receipt = journal
        .admit(OperationId::new(), &payload, payload.clone(), |_| {})
        .unwrap();
    journal
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
}
fn view(journal: &Journal) -> std::sync::Arc<super::CommittedSnapshot> {
    journal
        .committed_snapshot()
        .unwrap()
        .expect("published checkpoint required")
}

#[tokio::test]
async fn empty_missing_bounds_deadlines_and_indexed_full_row_copy_are_explicit() {
    let root = directory();
    let mut journal = open(root.path());
    assert!(journal.committed_snapshot().unwrap().is_none());
    journal.checkpoint(root.path(), apply).unwrap();
    let empty = view(&journal);
    assert_eq!(empty.boundary().sequence, 0);
    assert_eq!(
        empty.canonical_get_until(b"absent", 0, deadline()).unwrap(),
        None
    );
    put(&journal, "full", "complete payload").await;
    journal.checkpoint(root.path(), apply).unwrap();
    let full = view(&journal);
    assert_eq!(
        full.canonical_get_until(b"full", 16, deadline()).unwrap(),
        Some(b"complete payload".to_vec())
    );
    assert!(matches!(
        full.canonical_get_until(b"full", 15, deadline()),
        Err(PersistenceError::Capacity)
    ));
    assert!(matches!(
        full.canonical_get_until(b"full", mfn_core::v2::MAX_FRAME_BYTES + 1, deadline()),
        Err(PersistenceError::Capacity)
    ));
    assert!(matches!(
        full.canonical_get_until(&[1; 512], 16, deadline()),
        Err(PersistenceError::Capacity)
    ));
    assert!(matches!(
        full.canonical_get_until(b"", 16, deadline()),
        Err(PersistenceError::Capacity)
    ));
    assert!(matches!(
        full.canonical_get_until(b"full", 16, Instant::now()),
        Err(PersistenceError::Deadline)
    ));
    assert!(matches!(
        full.canonical_get_until(b"absent", 16, Instant::now()),
        Err(PersistenceError::Deadline)
    ));
    stop(&mut journal);
    assert_eq!(
        full.canonical_get_until(b"full", 16, deadline()).unwrap(),
        Some(b"complete payload".to_vec())
    );
}

#[tokio::test]
async fn old_handles_keep_exact_boundary_and_rows_across_two_publications_and_gc() {
    let root = directory();
    let mut journal = open(root.path());
    put(&journal, "full", "original").await;
    let first = journal.checkpoint(root.path(), apply).unwrap();
    let old = view(&journal);
    put(&journal, "full", "replacement").await;
    journal.checkpoint(root.path(), apply).unwrap();
    put(&journal, "third", "future").await;
    journal.checkpoint(root.path(), apply).unwrap();
    assert!(!root
        .path()
        .join(first.body.snapshot.unwrap().file.path)
        .exists());
    assert_eq!(old.boundary().sequence, 1);
    assert_eq!(
        old.canonical_get_until(b"full", 64, deadline()).unwrap(),
        Some(b"original".to_vec())
    );
    assert_eq!(
        old.canonical_get_until(b"third", 64, deadline()).unwrap(),
        None
    );
    let latest = view(&journal);
    assert_eq!(latest.boundary().sequence, 3);
    assert_eq!(
        latest.canonical_get_until(b"full", 64, deadline()).unwrap(),
        Some(b"replacement".to_vec())
    );
    stop(&mut journal);
}
