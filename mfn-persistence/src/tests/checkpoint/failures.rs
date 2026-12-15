use super::{checkpoint, open};
use crate::{
    tests::{stop, submit},
    Journal, JournalConfig, PersistenceError,
};
use std::time::Duration;

#[tokio::test]
async fn failed_candidate_preserves_published_checkpoint_and_every_source() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    submit(&journal, "old");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let original = checkpoint(&journal, root.path());
    submit(&journal, "new");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let error = journal.checkpoint(root.path(), |_, _| {
        Err(PersistenceError::Corrupt("injected reconstruction failure"))
    });
    assert!(error.is_err());
    let checkpoints = std::fs::read_dir(root.path())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "mdb")
        })
        .count();
    assert_eq!(
        checkpoints, 1,
        "failed private candidates must not accumulate"
    );
    let published = crate::manifest::load(root.path()).unwrap();
    assert_eq!(published.body.snapshot, original.body.snapshot);
    assert!(root
        .path()
        .join(original.body.snapshot.unwrap().file.path)
        .exists());
    stop(&mut journal);
    let (mut journal, rows, report) = open(root.path());
    assert_eq!(rows.len(), 2);
    assert_eq!(report.checkpoint_sequence, 1);
    assert_eq!(report.events_replayed, 1);
    stop(&mut journal);
}

#[tokio::test]
async fn committed_checkpoint_corruption_fails_closed_and_preserves_original_bytes() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    submit(&journal, "stored");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let name = checkpoint(&journal, root.path())
        .body
        .snapshot
        .unwrap()
        .file
        .path;
    stop(&mut journal);
    let path = root.path().join(name);
    let mut damaged = std::fs::read(&path).unwrap();
    damaged[0] ^= 1;
    std::fs::write(&path, &damaged).unwrap();
    assert!(Journal::open_state(root.path(), JournalConfig::default(), |_| Ok(())).is_err());
    assert_eq!(std::fs::read(path).unwrap(), damaged);
}

#[test]
fn unsupported_or_corrupt_published_manifest_is_not_bypassed_by_the_wal() {
    let _isolation = crate::tests::serial();
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    stop(&mut journal);
    let path = root.path().join("manifest.v2.json");
    let bytes = std::fs::read(&path).unwrap();
    let mut damaged: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    damaged["body"]["version"] = serde_json::json!(99);
    let damaged = serde_json::to_vec(&damaged).unwrap();
    std::fs::write(&path, &damaged).unwrap();
    assert!(Journal::open(root.path(), JournalConfig::default(), |_| Ok(())).is_err());
    assert_eq!(std::fs::read(path).unwrap(), damaged);
}
