//! The stored format: a store written by the earlier format (format 1, which
//! also kept memory records) refuses to open with its own clear error,
//! whether the older bytes are in the journal or in a checkpoint, and is
//! left as it was; a format this layer does not know is corrupt, never read.
use super::directory;
use super::mapping::crash::raw_journal;
use crate::v2::{checkpoint, DsrStore, StoreConfig, StoreError};
use mfn_core::v2::OperationId;
use mfn_persistence::PersistenceError;
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

fn pool_put(format: u64) -> Value {
    json!({"format_version": format, "kind": "pool_put", "pool_id": "a",
        "descriptor": {"vector_space": {"id": "s", "dimensions": 2, "mode": "caller"}, "capacity": 4}})
}

/// A record effect as format 1 journalled every memory put.
fn record_put() -> Value {
    json!({"format_version": 1, "kind": "memory_put", "pool_id": "a",
        "record": {"memory": {"memory_id": "1", "content": "an old record"}}})
}

fn append(root: &Path, payloads: &[Value]) {
    let mut journal = raw_journal(root);
    for payload in payloads {
        let intent = json!({"appended": payload["kind"]});
        journal
            .admit(OperationId::new(), &intent, payload.clone(), |_| {})
            .unwrap();
    }
    journal.shutdown(Duration::from_secs(5)).unwrap();
}

fn open(root: &Path) -> crate::v2::Result<DsrStore> {
    DsrStore::open(root, StoreConfig::default()).map(|(store, _)| store)
}

fn older(root: &Path) {
    let error = open(root).err().expect("an older store must not open");
    assert!(matches!(error, StoreError::OlderFormat), "{error:?}");
    let message = error.to_string();
    assert!(message.contains("older format"), "{message}");
    assert!(message.contains("does not migrate"), "{message}");
}

/// The journal still holds every event it held: the refusal wrote nothing.
fn untouched(root: &Path, events: usize) {
    let found = super::mapping::crash::payloads(root);
    assert_eq!(found.len(), events);
}

#[test]
fn a_journal_of_the_older_format_refuses_to_open_and_is_left_as_it_was() {
    for payloads in [vec![pool_put(1)], vec![pool_put(2), record_put()]] {
        let root = directory();
        append(root.path(), &payloads);
        older(root.path());
        older(root.path());
        untouched(root.path(), payloads.len());
    }
}

/// A checkpoint holding what format 1 wrote besides a current pool row.
fn checkpointed(root: &Path, row: (Vec<u8>, Vec<u8>)) {
    append(root, &[pool_put(2)]);
    let mut journal = raw_journal(root);
    let mut extra = Some(row);
    journal
        .checkpoint(root, |txn, event| {
            checkpoint::apply(txn, event)?;
            if let Some((key, value)) = extra.take() {
                txn.put(&key, &value)?;
            }
            Ok(())
        })
        .expect("a checkpoint");
    journal.shutdown(Duration::from_secs(5)).unwrap();
}

#[test]
fn a_checkpoint_of_the_older_format_refuses_to_open() {
    let mut record_key = vec![1];
    record_key.extend_from_slice(b"a\0");
    record_key.extend_from_slice(&1u64.to_be_bytes());
    let record = serde_json::to_vec(&record_put()).unwrap();
    let mut mapping_key = vec![4];
    mapping_key.extend_from_slice(b"a\0\0");
    let old_pool = serde_json::to_vec(&pool_put(1)).unwrap();
    let mut pool_key = vec![0];
    pool_key.extend_from_slice(b"a");
    for row in [
        (record_key, record),
        (mapping_key, vec![1, 0, 0]),
        (pool_key, old_pool),
    ] {
        let root = directory();
        checkpointed(root.path(), row);
        older(root.path());
    }
}

#[test]
fn a_format_newer_than_this_layer_is_corrupt_not_read() {
    let root = directory();
    append(root.path(), &[pool_put(3)]);
    let error = open(root.path()).err().expect("must not open");
    assert!(
        matches!(error, StoreError::Persistence(PersistenceError::Corrupt(_))),
        "{error:?}"
    );
}

#[test]
fn a_current_store_opens_and_writes_the_current_format() {
    let root = directory();
    append(root.path(), &[pool_put(2)]);
    let mut store = open(root.path()).unwrap();
    assert_eq!(store.stats().pools, 1);
    store.shutdown(Duration::from_secs(5)).unwrap();
    let payloads = super::mapping::crash::payloads(root.path());
    assert!(payloads
        .iter()
        .all(|payload| payload["format_version"] == 2));
}
