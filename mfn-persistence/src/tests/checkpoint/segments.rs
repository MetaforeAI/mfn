use super::{checkpoint, open};
use crate::{
    tests::{stop, submit},
    Journal, JournalConfig,
};
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn rotation_at_sixty_four_mib_preserves_groups_and_restarts_from_declared_sequences() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    for index in 0..8 {
        let value = json!({"key": "large", "index": index, "blob": "x".repeat(8_500_000)});
        journal
            .admit(
                mfn_core::v2::OperationId::new(),
                &value,
                value.clone(),
                |_| {},
            )
            .unwrap();
        journal.flush(Duration::from_secs(30)).await.unwrap();
    }
    let manifest = crate::manifest::load(root.path()).unwrap();
    assert_eq!(manifest.body.sealed_segments.len(), 1);
    let segment = &manifest.body.sealed_segments[0];
    assert_eq!(segment.starting_sequence, 1);
    assert_eq!(segment.ending_sequence, 8);
    assert!(segment.file.bytes >= 64 * 1024 * 1024);
    assert_eq!(manifest.body.active_starting_sequence, 9);
    submit(&journal, "tail");
    stop(&mut journal);
    let (mut journal, rows, report) = open(root.path());
    assert_eq!(rows["large"]["index"], 7);
    assert!(rows.contains_key("tail"));
    assert_eq!(report.events_replayed, 9);
    checkpoint(&journal, root.path());
    stop(&mut journal);
    let (mut journal, rows, report) = open(root.path());
    assert_eq!(rows.len(), 2);
    assert_eq!(report.events_replayed, 0);
    assert_eq!(report.committed_sequence, 9);
    stop(&mut journal);
}

#[tokio::test]
async fn committed_sealed_segment_corruption_preserves_source_and_rejects_startup() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    submit(&journal, "original");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let lease = journal.pin_checkpoint(uuid::Uuid::new_v4()).unwrap();
    let segment = lease.manifest.body.sealed_segments[0].file.path.clone();
    stop(&mut journal);
    let path = root.path().join(segment);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[40] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert!(Journal::open(root.path(), JournalConfig::default(), |_| Ok(())).is_err());
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[test]
fn owner_mismatch_is_rejected_before_any_canonical_callback_or_source_change() {
    let _isolation = crate::tests::serial();
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    stop(&mut journal);
    let config = JournalConfig {
        owner: "layer5".into(),
        ..JournalConfig::default()
    };
    assert!(Journal::open(root.path(), config, |_| panic!("foreign owner replay")).is_err());
}
