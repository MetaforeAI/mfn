use super::{checkpoint, open};
use crate::tests::{stop, submit};
use mfn_core::v2::{OperationId, ReceiptState};
use serde_json::json;
use std::time::Duration;

#[test]
fn empty_lmdb_checkpoint_round_trips_without_an_invented_event() {
    let _isolation = crate::tests::serial();
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    let manifest = checkpoint(&journal, root.path());
    assert_eq!(manifest.body.snapshot.unwrap().covered_sequence, 0);
    stop(&mut journal);
    let (mut journal, rows, report) = open(root.path());
    assert!(rows.is_empty());
    assert_eq!(report.committed_sequence, 0);
    assert_eq!(report.events_replayed, 0);
    stop(&mut journal);
}

#[tokio::test]
async fn snapshot_tail_and_repeat_recovery_preserve_original_receipt_and_full_payload() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    let first = submit(&journal, "first");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let checkpoint = checkpoint(&journal, root.path());
    assert_eq!(checkpoint.body.snapshot.unwrap().covered_sequence, 1);
    assert!(!root.path().join("journal.v2").exists());
    let second = submit(&journal, "second");
    stop(&mut journal);
    for _ in 0..2 {
        let (mut journal, rows, report) = open(root.path());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows["first"]["vector"], json!([3.0, 4.0]));
        assert_eq!(rows["first"]["metadata"]["tag"], "retained");
        assert_eq!(report.checkpoint_sequence, 1);
        assert_eq!(report.events_replayed, 1);
        assert_eq!(report.committed_sequence, 2);
        let receipt = journal
            .retry(first.operation_id, &rows["first"])
            .unwrap()
            .unwrap();
        assert_eq!(receipt.sequence, first.sequence);
        assert_eq!(receipt.writer_epoch, first.writer_epoch);
        assert_eq!(receipt.state, ReceiptState::Committed);
        assert_eq!(
            journal
                .status(second.operation_id)
                .unwrap()
                .unwrap()
                .sequence,
            2
        );
        stop(&mut journal);
    }
}

#[tokio::test]
async fn subsequent_checkpoint_reconstructs_prior_lmdb_plus_deletions_not_live_state() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    submit(&journal, "removed");
    submit(&journal, "kept");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let original = checkpoint(&journal, root.path())
        .body
        .snapshot
        .unwrap()
        .file
        .path;
    let delete = json!({"key": "removed", "deleted": true});
    journal
        .admit(OperationId::new(), &delete, delete.clone(), |_| {})
        .unwrap();
    journal.flush(Duration::from_secs(5)).await.unwrap();
    checkpoint(&journal, root.path());
    assert!(!root.path().join(original).exists());
    stop(&mut journal);
    let (mut journal, rows, report) = open(root.path());
    assert!(!rows.contains_key("removed"));
    assert!(rows.contains_key("kept"));
    assert_eq!(report.events_replayed, 0);
    assert_eq!(report.committed_sequence, 3);
    stop(&mut journal);
}
