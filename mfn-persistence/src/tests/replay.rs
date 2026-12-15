use super::{
    faults::{release, stalled},
    open, stop, submit,
};
use crate::CommitBoundary;
use mfn_core::v2::ReceiptState;
use std::time::Duration;

#[tokio::test]
async fn snapshot_replay_uses_committed_wal_and_never_live_pending_state() {
    let _isolation = super::serial_async().await;
    let directory = super::tempdir();
    let (mut journal, gate, started) = stalled(directory.path());
    let pending = submit(&journal, "pending");
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let boundary = CommitBoundary {
        store_generation: pending.store_generation,
        sequence: 0,
    };
    let report = journal
        .replay_committed(boundary, |_| panic!("no committed state"))
        .unwrap();
    assert_eq!(report.events_replayed, 0);
    assert!(journal
        .replay_committed(
            CommitBoundary {
                sequence: 1,
                ..boundary
            },
            |_| Ok(())
        )
        .is_err());
    release(&gate);
    let boundary = journal.flush(Duration::from_secs(5)).await.unwrap();
    let mut events = Vec::new();
    journal
        .replay_committed(boundary, |event| {
            events.push(event.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].receipt.state, ReceiptState::Committed);
    assert_eq!(events[0].payload["key"], "pending");
    stop(&mut journal);
}

#[tokio::test]
async fn a_fixed_watermark_replays_only_that_prefix_and_is_repeatable() {
    let _isolation = super::serial_async().await;
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    let first = submit(&journal, "one");
    submit(&journal, "two");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let boundary = CommitBoundary {
        store_generation: first.store_generation,
        sequence: first.sequence,
    };
    for _ in 0..2 {
        let mut events = Vec::new();
        let report = journal
            .replay_committed(boundary, |event| {
                events.push(event.clone());
                Ok(())
            })
            .unwrap();
        assert_eq!(report.events_replayed, 1);
        assert_eq!(report.sequence, first.sequence);
        assert_eq!(events[0].payload["key"], "one");
    }
    assert!(journal
        .replay_committed(
            CommitBoundary {
                store_generation: uuid::Uuid::new_v4(),
                ..boundary
            },
            |_| Ok(())
        )
        .is_err());
    stop(&mut journal);
}
