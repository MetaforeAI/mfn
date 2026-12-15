//! `MFN_DSR_MAPPING_MISMATCH=discard`: a stored mapping the configured one
//! cannot use is discarded at open as its own journalled record, and the
//! pool starts unlearned and learns as a store that never learned. Replay
//! gives the same result from the checkpoint plus the tail, from the tail
//! alone over a checkpoint of the old rows, and after a kill between the
//! discard's append and its apply. Without the setting nothing is
//! discarded.
use super::held::taught;
use super::{crash, open_store, Engine, UNITS_AFTER};
use crate::v2::{tests::directory, StoreError};
use mfn_core::v2::{DsrMapping, DsrMappingMismatch};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

const PAIRS: [(DsrMapping, DsrMapping); 2] = [
    (DsrMapping::Grown, DsrMapping::Sparse),
    (DsrMapping::Sparse, DsrMapping::Grown),
];
const EVENTS: usize = 9;
const DISCARD: DsrMappingMismatch = DsrMappingMismatch::Discard;

/// A fingerprint without the process-lifetime discard count.
fn learned(mut fingerprint: Value) -> Value {
    fingerprint["mapping"]
        .as_object_mut()
        .unwrap()
        .remove("discarded");
    fingerprint
}

/// What a store that never learned before gives after `EVENTS` learns.
async fn fresh(mapping: DsrMapping) -> Value {
    let root = directory();
    let engine = Engine::fixture(root.path(), mapping).await;
    engine.learn(0..EVENTS).await;
    let fingerprint = learned(engine.fingerprint().await);
    engine.stop();
    fingerprint
}

fn refused(root: &Path, mapping: DsrMapping) {
    let error = open_store(root, mapping, DsrMappingMismatch::Refuse).err();
    assert!(
        matches!(error, Some(StoreError::MappingRefused(_))),
        "{error:?}"
    );
}

/// Opened with the discard setting: unlearned, counted, the pools intact.
async fn discarded(root: &Path, mapping: DsrMapping) -> Engine {
    let engine = Engine::open_with(root, mapping, DISCARD);
    let section = engine.stats().await["mapping"].clone();
    assert_eq!(section["discarded"], 1, "{section}");
    assert_eq!(
        (section["mappings"].as_u64(), section["events"].as_u64()),
        (Some(0), Some(0))
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    assert_eq!(
        engine.store.mapping_digest_until("a", deadline).unwrap(),
        None
    );
    assert_eq!(engine.store.stats().pools, 2, "pools untouched");
    engine
}

#[tokio::test]
async fn a_discard_at_open_is_journalled_and_reopens_from_checkpoint_and_tail() {
    for (old, new) in PAIRS {
        let expected = fresh(new).await;
        let root = directory();
        taught(root.path(), old).await;
        refused(root.path(), new);
        refused(root.path(), new);
        let engine = discarded(root.path(), new).await;
        engine.learn(0..5).await;
        engine.checkpoint_now().await;
        engine.learn(5..EVENTS).await;
        assert_eq!(learned(engine.fingerprint().await), expected, "live");
        engine.stop();
        for mismatch in [DsrMappingMismatch::Refuse, DISCARD] {
            let reopened = Engine::open_with(root.path(), new, mismatch);
            assert_eq!(reopened.stats().await["mapping"]["discarded"], 0);
            assert_eq!(learned(reopened.fingerprint().await), expected, "reopened");
            reopened.stop();
        }
        refused(root.path(), old);
    }
}

#[tokio::test]
async fn a_discard_in_the_tail_replays_over_a_checkpoint_of_the_old_rows() {
    for (old, new) in PAIRS {
        let expected = fresh(new).await;
        let root = directory();
        taught(root.path(), old).await;
        let engine = discarded(root.path(), new).await;
        engine.learn(0..EVENTS).await;
        engine.stop();
        for _ in 0..2 {
            let reopened = Engine::open(root.path(), new);
            assert_eq!(learned(reopened.fingerprint().await), expected);
            reopened.stop();
        }
    }
}

#[tokio::test]
async fn a_discard_replays_from_the_journal_tail_alone() {
    for (old, new) in PAIRS {
        let expected = fresh(new).await;
        let root = directory();
        let engine = Engine::fixture(root.path(), old).await;
        engine.learn(0..4).await;
        engine.stop();
        let engine = discarded(root.path(), new).await;
        engine.learn(0..EVENTS).await;
        engine.stop();
        let reopened = Engine::open(root.path(), new);
        assert_eq!(learned(reopened.fingerprint().await), expected);
        reopened.stop();
    }
}

/// The payload a discard journals.
pub(super) fn discard_payload(pool: &str) -> Value {
    json!({"format_version": 2, "kind": "mapping_discard", "pool_id": pool})
}

/// A kill between the discard's append and its apply: the record is
/// durable, so the reopen (with or without the setting) replays it.
#[tokio::test]
async fn a_discard_journalled_but_never_applied_replays_as_applied() {
    for (old, new) in PAIRS {
        let expected = fresh(new).await;
        for mismatch in [DsrMappingMismatch::Refuse, DISCARD] {
            let root = directory();
            let engine = Engine::fixture(root.path(), old).await;
            engine.learn(0..4).await;
            engine.stop();
            crash::append_unapplied(root.path(), discard_payload("a"));
            let unlearned = Engine::open(root.path(), old);
            assert_eq!(
                unlearned.stats().await["mapping"]["events"],
                0,
                "old rows gone"
            );
            unlearned.stop();
            let engine = Engine::open_with(root.path(), new, mismatch);
            assert_eq!(engine.stats().await["mapping"]["discarded"], 0);
            engine.learn(0..EVENTS).await;
            assert_eq!(learned(engine.fingerprint().await), expected);
            engine.stop();
        }
    }
}

/// Rows that do not restore (checkpointed without their header) are
/// refused by default and discarded with the setting.
#[tokio::test]
async fn rows_that_do_not_restore_are_discarded_only_with_the_setting() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    engine.learn(0..UNITS_AFTER).await;
    engine.stop();
    let mut journal = crash::raw_journal(root.path());
    journal.checkpoint(root.path(), crash::headerless).unwrap();
    journal.shutdown(Duration::from_secs(5)).unwrap();
    let error = open_store(root.path(), DsrMapping::Grown, DsrMappingMismatch::Refuse).err();
    let Some(StoreError::MappingRefused(message)) = error else {
        panic!("{error:?}");
    };
    assert!(message.contains("do not restore"), "{message}");
    let engine = discarded(root.path(), DsrMapping::Grown).await;
    engine.learn(0..EVENTS).await;
    assert_eq!(
        learned(engine.fingerprint().await),
        fresh(DsrMapping::Grown).await
    );
    engine.stop();
    let reopened = Engine::open(root.path(), DsrMapping::Grown);
    assert_eq!(reopened.stats().await["mapping"]["events"], EVENTS);
    reopened.stop();
}
