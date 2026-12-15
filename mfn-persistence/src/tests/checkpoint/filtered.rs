use super::{apply, checkpoint, open};
use crate::tests::{stop, submit};
use std::time::{Duration, Instant};

#[tokio::test]
async fn filtered_checkpoint_drops_selected_rows_and_remains_durably_readable() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    submit(&journal, "settled-1");
    submit(&journal, "active-1");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let first = checkpoint(&journal, root.path());
    assert_eq!(first.body.snapshot.unwrap().covered_sequence, 2);

    submit(&journal, "active-2");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let second = journal
        .publish_filtered(
            root.path(),
            Instant::now() + Duration::from_secs(30),
            |key, _| Ok(!key.starts_with(b"settled-")),
            apply,
        )
        .unwrap();
    assert_eq!(second.body.snapshot.unwrap().covered_sequence, 3);

    let view = journal.committed_snapshot().unwrap().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    assert!(view
        .canonical_get_until(b"settled-1", 64 * 1024, deadline)
        .unwrap()
        .is_none());
    assert!(view
        .canonical_get_until(b"active-1", 64 * 1024, deadline)
        .unwrap()
        .is_some());
    assert!(view
        .canonical_get_until(b"active-2", 64 * 1024, deadline)
        .unwrap()
        .is_some());
    drop(view);
    stop(&mut journal);

    let (mut journal, rows, report) = open(root.path());
    assert!(!rows.contains_key("settled-1"));
    assert!(rows.contains_key("active-1"));
    assert!(rows.contains_key("active-2"));
    assert_eq!(report.checkpoint_sequence, 3);
    assert_eq!(report.events_replayed, 0);
    stop(&mut journal);
}

#[tokio::test]
async fn idle_journal_after_checkpoint_never_triggers_time_based_checkpoint() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    assert!(!journal.checkpoint_due(u64::MAX).unwrap());
    submit(&journal, "one");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    assert!(journal.checkpoint_due(u64::MAX).unwrap());
    checkpoint(&journal, root.path());
    assert!(!journal.checkpoint_due(u64::MAX).unwrap());
    stop(&mut journal);
}
