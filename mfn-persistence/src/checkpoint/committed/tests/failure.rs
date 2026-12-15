use super::*;

fn fails_second_group(path: &Path) -> Journal {
    Journal::open_with_writer(
        path,
        JournalConfig::default(),
        |_| Ok(()),
        |files, shared| {
            crate::worker::run_with_commit(files, &shared, |file, batch, sequence| {
                if sequence > 1 {
                    return Err(std::io::Error::other("injected WAL write failure").into());
                }
                crate::frame::write_group(file, batch, sequence)
            });
        },
    )
    .unwrap()
    .0
}

#[tokio::test]
async fn unrelated_wal_failure_keeps_previously_committed_snapshot_honest_and_readable() {
    let root = directory();
    let mut journal = fails_second_group(root.path());
    put(&journal, "full", "durable prefix").await;
    journal.checkpoint(root.path(), apply).unwrap();
    let old = view(&journal);
    let value = json!({"key": "failed", "value": "must not appear in checkpoint"});
    let receipt = journal
        .admit(OperationId::new(), &value, value.clone(), |_| {})
        .unwrap();
    let failed = journal
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(failed.state, mfn_core::v2::ReceiptState::Failed);
    assert!(!journal.healthy());
    assert!(std::sync::Arc::ptr_eq(&old, &view(&journal)));
    assert_eq!(
        old.canonical_get_until(b"full", 64, deadline()).unwrap(),
        Some(b"durable prefix".to_vec())
    );
    assert_eq!(
        old.canonical_get_until(b"failed", 64, deadline()).unwrap(),
        None
    );
    assert!(matches!(
        journal.shutdown(Duration::from_secs(5)),
        Err(PersistenceError::WriterFailed)
    ));
}

#[tokio::test]
async fn detected_committed_source_corruption_fences_cached_reads_without_destroying_bytes() {
    use std::io::Write;
    let root = directory();
    let mut journal = open(root.path());
    put(&journal, "full", "durable prefix").await;
    let manifest = journal.checkpoint(root.path(), apply).unwrap();
    let cached = view(&journal);
    let path = root.path().join(manifest.body.snapshot.unwrap().file.path);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"corrupt")
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    assert!(matches!(
        journal.checkpoint(root.path(), apply),
        Err(PersistenceError::Corrupt(_))
    ));
    assert!(matches!(
        journal.committed_snapshot(),
        Err(PersistenceError::WriterFailed)
    ));
    assert!(matches!(
        cached.canonical_get_until(b"full", 64, deadline()),
        Err(PersistenceError::WriterFailed)
    ));
    assert_eq!(std::fs::read(path).unwrap(), original);
    assert!(matches!(
        journal.shutdown(Duration::from_secs(5)),
        Err(PersistenceError::WriterFailed)
    ));
}
