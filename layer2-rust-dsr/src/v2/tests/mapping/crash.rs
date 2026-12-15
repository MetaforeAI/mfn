//! A learn that reached the journal but was never applied (a kill between
//! append and apply) replays to the mapping a live learn gives; journalled
//! or checkpointed mapping rows that break the row rules fail closed.
use super::{Engine, UNITS_AFTER, VARIANTS};
use crate::v2::{checkpoint, effect::Effect, learned::rows as mapping_rows, tests::directory};
use crate::v2::{DsrStore, StoreConfig, StoreError};
use mfn_core::v2::{DsrMapping, OperationId};
use mfn_persistence::{checkpoint::CheckpointTxn, Event, Journal, JournalConfig, PersistenceError};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

pub(in crate::v2::tests) fn raw_journal(root: &Path) -> Journal {
    let config = JournalConfig {
        owner: "layer2".into(),
        ..Default::default()
    };
    Journal::open(root, config, |_| Ok(())).unwrap().0
}

/// Every event payload of a stopped store's journal, in order.
pub(in crate::v2::tests) fn payloads(root: &Path) -> Vec<Value> {
    let mut found = Vec::new();
    let config = JournalConfig {
        owner: "layer2".into(),
        ..Default::default()
    };
    let (mut journal, _) = Journal::open(root, config, |event: &Event| {
        found.push(event.payload.clone());
        Ok(())
    })
    .unwrap();
    journal.shutdown(Duration::from_secs(5)).unwrap();
    found
}

/// Appends `payload` to a stopped store's journal with no apply at all.
pub(super) fn append_unapplied(root: &Path, payload: Value) {
    let mut journal = raw_journal(root);
    let intent = json!({"operation": "internal.mapping.learn", "appended": "unapplied"});
    let id = OperationId::new();
    journal.admit(id, &intent, payload, |_| {}).unwrap();
    journal.shutdown(Duration::from_secs(5)).unwrap();
}

#[tokio::test]
async fn a_learn_journalled_but_never_applied_replays_to_the_live_mapping() {
    for mapping in VARIANTS {
        let reference = directory();
        let engine = Engine::fixture(reference.path(), mapping).await;
        engine.learn(0..4).await;
        let expected = engine.fingerprint().await;
        engine.stop();
        let last = payloads(reference.path()).pop().unwrap();
        assert_eq!(last["kind"], "mapping_learn");
        let root = directory();
        let engine = Engine::fixture(root.path(), mapping).await;
        engine.learn(0..3).await;
        engine.stop();
        append_unapplied(root.path(), last);
        let reopened = Engine::open(root.path(), mapping);
        assert_eq!(reopened.fingerprint().await, expected, "{mapping:?}");
        reopened.stop();
    }
}

fn open_error(root: &Path) -> StoreError {
    let config = StoreConfig {
        mapping: DsrMapping::Grown,
        ..StoreConfig::default()
    };
    DsrStore::open(root, config).err().expect("must not open")
}

fn corrupt(error: StoreError) {
    assert!(
        matches!(error, StoreError::Persistence(PersistenceError::Corrupt(_))),
        "{error:?}"
    );
}

fn unrestorable(error: StoreError) {
    let StoreError::MappingRefused(message) = &error else {
        panic!("{error:?}");
    };
    assert!(message.contains("do not restore"), "{message}");
}

/// A store with `learned` learns, then learn number `learned` of the same
/// stream, damaged, appended unapplied.
async fn damaged(learned: usize, damage: impl Fn(&mut Value)) -> tempfile::TempDir {
    let reference = directory();
    let engine = Engine::fixture(reference.path(), DsrMapping::Grown).await;
    engine.learn(0..learned + 1).await;
    engine.stop();
    let mut payload = payloads(reference.path()).pop().unwrap();
    damage(&mut payload["learn"]);
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    engine.learn(0..learned).await;
    engine.stop();
    append_unapplied(root.path(), payload);
    root
}

#[tokio::test]
async fn journalled_learns_that_break_the_row_rules_fail_closed() {
    let headless = damaged(UNITS_AFTER, |learn| {
        learn["rows"].as_array_mut().unwrap().remove(0);
    });
    unrestorable(open_error(headless.await.path()));
    let short = damaged(UNITS_AFTER, |learn| {
        // Remove the canonical row, not merely an update to an already-held row.
        // The header must still declare it, so recovery must refuse the mismatch.
        let removed = learn["rows"].as_array_mut().unwrap().pop().unwrap();
        learn["deleted"]
            .as_array_mut()
            .unwrap()
            .push(removed["key"].clone());
    });
    unrestorable(open_error(short.await.path()));
    let foreign = damaged(UNITS_AFTER, |learn| {
        learn["rows"][1]["value"] = json!("AAAA")
    });
    unrestorable(open_error(foreign.await.path()));
    let unknown = damaged(UNITS_AFTER, |learn| learn["embeddings"] = json!([[1.0]]));
    corrupt(open_error(unknown.await.path()));
    let base64 = damaged(UNITS_AFTER, |learn| learn["rows"][0]["key"] = json!("AA"));
    corrupt(open_error(base64.await.path()));
}

/// Checkpoint `apply` that drops every mapping header row it would write.
pub(super) fn headerless(
    txn: &mut CheckpointTxn<'_>,
    event: &Event,
) -> mfn_persistence::Result<()> {
    let effect = checkpoint::decode(&event.payload)?;
    let Effect::MappingLearn { pool_id, mut learn } = effect else {
        return checkpoint::apply(txn, event);
    };
    learn.rows.retain(|row| row.key.0 != [0]);
    mapping_rows::checkpoint(txn, &pool_id, &learn)
}

#[tokio::test]
async fn checkpointed_rows_without_their_header_fail_closed() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    engine.learn(0..UNITS_AFTER).await;
    engine.stop();
    let mut journal = raw_journal(root.path());
    journal
        .checkpoint(root.path(), headerless)
        .expect("a checkpoint without header rows");
    journal.shutdown(Duration::from_secs(5)).unwrap();
    unrestorable(open_error(root.path()));
}

/// Rows written for another seed (pool "a"'s first learn replayed into pool
/// "b") carry another setup: the store refuses to open, as for a variant
/// or configuration change.
#[tokio::test]
async fn rows_of_another_seed_refuse_to_open() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    engine.learn(0..1).await;
    let space = json!({"id": "map-space", "dimensions": super::DIMENSIONS, "mode": "caller"});
    let payload = json!({"capacity": 4, "vector_space": space});
    let created = engine
        .send(super::request("pool.put", Some("b"), payload))
        .await;
    assert_eq!(created.status, mfn_binary_protocol::v2::Status::Committed);
    engine.stop();
    let all = payloads(root.path());
    let mut learn = all
        .into_iter()
        .find(|p| p["kind"] == "mapping_learn")
        .unwrap();
    learn["pool_id"] = json!("b");
    append_unapplied(root.path(), learn);
    let error = open_error(root.path());
    let StoreError::MappingRefused(message) = &error else {
        panic!("{error:?}");
    };
    assert!(message.contains("seed"), "{message}");
}
