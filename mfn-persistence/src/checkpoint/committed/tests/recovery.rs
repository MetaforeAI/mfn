use super::*;
use std::io::Write;

#[tokio::test]
async fn published_view_recovers_and_includes_no_newer_committed_tail_rows() {
    let root = directory();
    let mut journal = open(root.path());
    put(&journal, "old", "checkpoint").await;
    journal.checkpoint(root.path(), apply).unwrap();
    put(&journal, "tail", "committed WAL only").await;
    stop(&mut journal);
    let mut journal = open(root.path());
    let snapshot = view(&journal);
    assert_eq!(snapshot.boundary().sequence, 1);
    assert_eq!(
        snapshot
            .canonical_get_until(b"old", 64, deadline())
            .unwrap(),
        Some(b"checkpoint".to_vec())
    );
    assert_eq!(
        snapshot
            .canonical_get_until(b"tail", 64, deadline())
            .unwrap(),
        None
    );
    stop(&mut journal);
}

#[tokio::test]
async fn corrupt_published_checkpoint_is_rejected_before_any_tail_is_trimmed() {
    let root = directory();
    let mut journal = open(root.path());
    put(&journal, "full", "committed").await;
    let manifest = journal.checkpoint(root.path(), apply).unwrap();
    stop(&mut journal);
    let snapshot = root.path().join(manifest.body.snapshot.unwrap().file.path);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&snapshot)
        .unwrap()
        .write_all(b"corrupt")
        .unwrap();
    let active = root.path().join(manifest.body.active_path);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&active)
        .unwrap()
        .write_all(b"torn-tail")
        .unwrap();
    let before_snapshot = std::fs::read(&snapshot).unwrap();
    let before_active = std::fs::read(&active).unwrap();
    assert!(matches!(
        Journal::open_state(root.path(), JournalConfig::default(), |_| Ok(())),
        Err(PersistenceError::Corrupt(_))
    ));
    assert_eq!(std::fs::read(snapshot).unwrap(), before_snapshot);
    assert_eq!(std::fs::read(active).unwrap(), before_active);
}

#[tokio::test]
async fn cached_get_does_not_reopen_or_rescan_the_snapshot_path() {
    let root = directory();
    let mut journal = open(root.path());
    put(&journal, "full", "mapped immutable").await;
    let manifest = journal.checkpoint(root.path(), apply).unwrap();
    let snapshot = view(&journal);
    let path = root.path().join(manifest.body.snapshot.unwrap().file.path);
    let moved = root.path().join("retained-test-original");
    std::fs::rename(&path, &moved).unwrap();
    let mut replacement = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    replacement.write_all(b"not LMDB").unwrap();
    let scans = snapshot.reader().scan_count();
    for _ in 0..100 {
        assert!(std::sync::Arc::ptr_eq(&snapshot, &view(&journal)));
        assert_eq!(
            snapshot
                .canonical_get_until(b"full", 64, deadline())
                .unwrap(),
            Some(b"mapped immutable".to_vec())
        );
    }
    assert_eq!(snapshot.reader().scan_count(), scans);
    std::fs::remove_file(&path).unwrap();
    std::fs::rename(moved, path).unwrap();
    stop(&mut journal);
}
