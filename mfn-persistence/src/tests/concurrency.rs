use super::{open, stop};
use crate::{Journal, JournalConfig, PersistenceError};
use mfn_core::v2::OperationId;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[test]
fn concurrent_admission_applies_once_in_wal_sequence_order() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let journal = Arc::new(open(directory.path()));
    let applied = Arc::new(Mutex::new(Vec::new()));
    let threads = (0..8)
        .map(|thread| {
            let journal = Arc::clone(&journal);
            let applied = Arc::clone(&applied);
            std::thread::spawn(move || {
                for index in 0..20 {
                    let id = OperationId::new();
                    let intent = json!({"thread": thread, "index": index});
                    let receipt = journal
                        .admit(id, &intent, intent.clone(), |receipt| {
                            applied.lock().unwrap().push(receipt.sequence);
                        })
                        .unwrap();
                    let retry = journal
                        .admit(
                            id,
                            &intent,
                            json!({"different_generated_effect": true}),
                            |_| panic!("duplicate apply"),
                        )
                        .unwrap();
                    assert_eq!(receipt.sequence, retry.sequence);
                }
            })
        })
        .collect::<Vec<_>>();
    for thread in threads {
        thread.join().unwrap();
    }
    let mut journal = Arc::try_unwrap(journal).ok().unwrap();
    stop(&mut journal);
    assert_eq!(*applied.lock().unwrap(), (1..=160).collect::<Vec<_>>());
    let mut sequences = Vec::new();
    let (mut journal, report) =
        Journal::open(directory.path(), JournalConfig::default(), |event| {
            sequences.push(event.receipt.sequence);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.events_replayed, 160);
    assert_eq!(sequences, (1..=160).collect::<Vec<_>>());
    stop(&mut journal);
}

#[test]
fn a_restarted_operation_keeps_its_hash_identity_without_reapplying() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    let id = OperationId::new();
    let intent = json!({"intent": "retained"});
    let first = journal
        .admit(id, &intent, json!({"generated_at": 1}), |_| {})
        .unwrap();
    stop(&mut journal);
    let mut journal = open(directory.path());
    let retry = journal
        .admit(id, &intent, json!({"generated_at": 2}), |_| {
            panic!("must not reapply")
        })
        .unwrap();
    assert_eq!(retry.sequence, first.sequence);
    assert_eq!(retry.writer_epoch, first.writer_epoch);
    assert_eq!(journal.retry(id, &intent).unwrap().unwrap(), retry);
    assert!(journal.retry(id, &json!({"intent": "different"})).is_err());
    assert!(journal
        .retry(OperationId::new(), &intent)
        .unwrap()
        .is_none());
    assert!(matches!(
        journal.admit(id, &json!({"intent": "changed"}), json!({}), |_| {}),
        Err(PersistenceError::Conflict)
    ));
    stop(&mut journal);
}
