use super::*;
use lmdb::{Cursor, Environment, EnvironmentFlags, Transaction, WriteFlags};
use std::io::Write;

fn alter_receipt(path: &Path) {
    let env = Environment::new()
        .set_max_dbs(3)
        .set_flags(EnvironmentFlags::NO_SUB_DIR)
        .open_with_permissions(path, 0o600)
        .unwrap();
    let receipts = env.open_db(Some("receipts")).unwrap();
    let mut txn = env.begin_rw_txn().unwrap();
    let key = {
        let cursor = txn.open_ro_cursor(receipts).unwrap();
        cursor
            .get(None, None, lmdb_sys::MDB_FIRST)
            .unwrap()
            .0
            .unwrap()
            .to_vec()
    };
    let mut entry: crate::state::Entry =
        serde_json::from_slice(txn.get(receipts, &key).unwrap()).unwrap();
    entry.receipt.sequence += 1;
    txn.put(
        receipts,
        &key,
        &serde_json::to_vec(&entry).unwrap(),
        WriteFlags::empty(),
    )
    .unwrap();
    txn.commit().unwrap();
    env.sync(true).unwrap();
}

#[tokio::test]
async fn checksummed_but_invalid_receipt_source_rejects_without_truncating_tail() {
    let root = directory();
    let mut journal = open(root.path());
    put(&journal, "full", "canonical").await;
    let mut manifest = journal.checkpoint(root.path(), apply).unwrap();
    stop(&mut journal);
    drop(journal);
    let name = manifest.body.snapshot.as_ref().unwrap().file.path.clone();
    let snapshot = root.path().join(&name);
    alter_receipt(&snapshot);
    manifest.body.snapshot.as_mut().unwrap().file =
        crate::manifest::digest_file(root.path(), &name).unwrap();
    let manifest = crate::Manifest::new(manifest.body).unwrap();
    crate::manifest::publish(root.path(), &manifest).unwrap();
    let active = root.path().join(manifest.body.active_path);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&active)
        .unwrap()
        .write_all(b"torn")
        .unwrap();
    let original = std::fs::read(&snapshot).unwrap();
    let tail = std::fs::read(&active).unwrap();
    assert!(matches!(
        Journal::open_state(root.path(), JournalConfig::default(), |_| Ok(())),
        Err(PersistenceError::Corrupt(_))
    ));
    assert_eq!(std::fs::read(snapshot).unwrap(), original);
    assert_eq!(std::fs::read(active).unwrap(), tail);
}
