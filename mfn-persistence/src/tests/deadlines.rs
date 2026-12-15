use super::{open, serial, stop, tempdir};
use crate::PersistenceError;
use mfn_core::v2::OperationId;
use serde_json::json;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[test]
fn expired_admission_never_calls_apply_or_creates_a_receipt() {
    let _isolation = serial();
    let directory = tempdir();
    let mut journal = open(directory.path());
    let id = OperationId::new();
    let applied = AtomicBool::new(false);
    let result = journal.admit_until(id, &json!({"x": 1}), json!({}), Instant::now(), |_| {
        applied.store(true, Ordering::SeqCst);
    });
    assert!(matches!(result, Err(PersistenceError::Deadline)));
    assert!(!applied.load(Ordering::SeqCst));
    assert!(journal.status(id).unwrap().is_none());
    assert_eq!(journal.committed_sequence().unwrap(), 0);
    stop(&mut journal);
}

#[test]
fn admission_lock_contention_obeys_the_original_deadline() {
    let _isolation = serial();
    let directory = tempdir();
    let mut journal = open(directory.path());
    let id = OperationId::new();
    std::thread::scope(|scope| {
        let held = journal.shared.lock().unwrap();
        let worker = scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_millis(20);
            journal.admit_until(id, &json!({}), json!({}), deadline, |_| {
                panic!("late apply")
            })
        });
        std::thread::sleep(Duration::from_millis(80));
        drop(held);
        assert!(matches!(
            worker.join().unwrap(),
            Err(PersistenceError::Deadline)
        ));
    });
    assert!(journal.status(id).unwrap().is_none());
    stop(&mut journal);
}

#[test]
fn old_experimental_intent_hashing_is_rejected_without_migration() {
    let _isolation = serial();
    let directory = tempdir();
    let mut journal = open(directory.path());
    stop(&mut journal);
    let path = directory.path().join("intent.v2");
    std::fs::write(&path, b"OLD-JSON").unwrap();
    let original = std::fs::read(directory.path().join("journal.v2")).unwrap();
    assert!(matches!(
        crate::Journal::open(directory.path(), Default::default(), |_| Ok(())),
        Err(PersistenceError::LegacyStorage)
    ));
    assert_eq!(
        std::fs::read(directory.path().join("journal.v2")).unwrap(),
        original
    );
    assert_eq!(std::fs::read(path).unwrap(), b"OLD-JSON");
}
