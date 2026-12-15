use super::super::{builder::Builder, Metadata};
use crate::{state::Entry, CommitBoundary};
use lmdb::Transaction;
use mfn_core::v2::{OperationId, Receipt, ReceiptState};
use uuid::Uuid;

fn builder(path: &std::path::Path) -> Builder {
    Builder::create(
        path,
        &Metadata {
            boundary: CommitBoundary {
                store_generation: Uuid::new_v4(),
                sequence: 1,
            },
            receipt_cutoff_us: 0,
        },
    )
    .unwrap()
}

#[test]
fn actual_multirow_effect_and_receipt_roll_at_128_rows() {
    let root = tempfile::tempdir().unwrap();
    let builder = builder(&root.path().join("candidate.mdb"));
    let mut tx = builder.transaction().unwrap();
    for index in 0u32..127 {
        tx.put(&index.to_be_bytes(), b"canonical").unwrap();
    }
    assert_eq!(tx.rows, 127);
    let entry = Entry {
        receipt: Receipt {
            store_generation: Uuid::new_v4(),
            writer_epoch: Uuid::new_v4(),
            sequence: 1,
            operation_id: OperationId::new(),
            state: ReceiptState::Committed,
        },
        hash: [1; 32],
    };
    builder.receipt(&mut tx, &entry, 0).unwrap();
    assert_eq!(tx.rows, 0);
    let view = tx.env.begin_ro_txn().unwrap();
    assert_eq!(
        view.get(tx.canonical, &0u32.to_be_bytes()).unwrap(),
        b"canonical"
    );
    drop(view);
    tx.commit().unwrap();
    builder.finish().unwrap();
}

#[test]
fn tiny_patch_rewriting_large_canonical_row_counts_actual_bytes() {
    let root = tempfile::tempdir().unwrap();
    let builder = builder(&root.path().join("candidate.mdb"));
    let mut tx = builder.transaction().unwrap();
    tx.put(b"small", b"record").unwrap();
    assert_eq!(tx.rows, 1);
    let large = vec![b'x'; 2 * 1024 * 1024];
    tx.put(b"large", &large).unwrap();
    assert_eq!((tx.rows, tx.bytes), (0, 0));
    let view = tx.env.begin_ro_txn().unwrap();
    assert_eq!(
        view.get(tx.canonical, &b"large").unwrap().len(),
        large.len()
    );
    drop(view);
    tx.put(b"prefix-a", b"one").unwrap();
    tx.put(b"prefix-b", b"two").unwrap();
    tx.delete_prefix(b"prefix-").unwrap();
    assert!(tx.get(b"prefix-a").unwrap().is_none());
    assert!(tx.get(b"prefix-b").unwrap().is_none());
    tx.delete(b"large").unwrap();
    assert_eq!((tx.rows, tx.bytes), (0, 0));
    tx.commit().unwrap();
    builder.finish().unwrap();
}

#[test]
fn prefix_work_and_large_deletions_honor_original_checkpoint_deadline() {
    let root = tempfile::tempdir().unwrap();
    let builder = builder(&root.path().join("candidate.mdb"));
    let mut tx = builder.transaction().unwrap();
    tx.put(b"prefix-a", b"one").unwrap();
    tx.put(b"prefix-b", b"two").unwrap();
    tx.deadline = Some(std::time::Instant::now());
    assert!(matches!(
        tx.delete_prefix(b"prefix-"),
        Err(crate::PersistenceError::Deadline)
    ));
    assert!(matches!(
        tx.visit_prefix(b"prefix-", |_, _| Ok(())),
        Err(crate::PersistenceError::Deadline)
    ));
    tx.deadline = None;
    assert!(tx.get(b"prefix-a").unwrap().is_some());
    tx.delete_prefix_before(b"prefix-", b"prefix-b").unwrap();
    assert!(tx.get(b"prefix-a").unwrap().is_none());
    assert!(tx.get(b"prefix-b").unwrap().is_some());
    tx.commit().unwrap();
    builder.finish().unwrap();
}
