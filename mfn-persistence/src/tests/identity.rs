use super::{open, stop, submit, tempdir};
use crate::PersistenceError;
use mfn_core::v2::{OperationId, ReceiptIdentity, ReceiptState};
use serde_json::json;
use std::time::{Duration, Instant};

#[test]
fn stale_prepared_identity_rejects_without_reservation_or_apply() {
    let _isolation = super::serial();
    let root = tempdir();
    let mut journal = open(root.path());
    let id = OperationId::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let expected = journal.next_identity_until(id, deadline).unwrap();
    submit(&journal, "intervening mutation");
    let applied = std::cell::Cell::new(false);
    assert!(matches!(
        journal.admit_prepared_until(expected, &json!({}), json!({}), deadline, |_| applied
            .set(true)),
        Err(PersistenceError::Conflict)
    ));
    assert!(!applied.get());
    assert!(journal.status(id).unwrap().is_none());
    assert_eq!(journal.metrics().unwrap().admitted_sequence, 1);
    stop(&mut journal);
}

#[tokio::test]
async fn validated_canonical_durability_is_lock_free_and_does_not_expire_with_ledger() {
    let _isolation = super::serial_async().await;
    let root = tempdir();
    let mut journal = open(root.path());
    let receipt = submit(&journal, "canonical origin");
    let identity = ReceiptIdentity::from(&receipt);
    journal
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
    let mut guard = journal.shared.state.lock().unwrap();
    guard.expire_receipts(u64::MAX);
    assert!(guard.ledger.is_empty());
    let started = Instant::now();
    assert_eq!(journal.canonical_state(identity), ReceiptState::Committed);
    assert!(started.elapsed() < Duration::from_millis(100));
    drop(guard);
    stop(&mut journal);
    let mut journal = open(root.path());
    assert_eq!(journal.canonical_state(identity), ReceiptState::Committed);
    let mut wrong_generation = identity;
    wrong_generation.store_generation = uuid::Uuid::new_v4();
    assert_eq!(
        journal.canonical_state(wrong_generation),
        ReceiptState::Unknown
    );
    stop(&mut journal);
}

#[tokio::test]
async fn stalled_origin_never_claims_commit_and_background_continuation_remains_owned() {
    let _isolation = super::serial_async().await;
    let root = tempdir();
    let (mut journal, gate, started) = super::faults::stalled(root.path());
    let receipt = submit(&journal, "stalled");
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let origin = ReceiptIdentity::from(&receipt);
    let guard = journal.shared.state.lock().unwrap();
    assert_eq!(journal.canonical_state(origin), ReceiptState::Accepted);
    drop(guard);
    super::faults::release(&gate);
    journal
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(journal.canonical_state(origin), ReceiptState::Committed);
    stop(&mut journal);
}

#[test]
fn prepared_hash_admission_matches_retry_and_rejects_differing_intent() {
    let _isolation = super::serial();
    let root = tempdir();
    let mut journal = open(root.path());
    let id = OperationId::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let intent = json!({"operation": "turn.write", "pool_id": "a", "payload": {"k": 1}});
    let hash = mfn_core::v2::canonical_intent_hash(&intent).unwrap();
    let expected = journal.next_identity_until(id, deadline).unwrap();
    let applied = std::cell::Cell::new(0);
    let receipt = journal
        .admit_prepared_hash_until(expected, hash, json!({"effect": "v1"}), deadline, |_| {
            applied.set(applied.get() + 1)
        })
        .unwrap();
    assert_eq!(applied.get(), 1);
    assert_eq!(ReceiptIdentity::from(&receipt), expected);
    let matched = journal.retry_until(id, &intent, deadline).unwrap().unwrap();
    assert_eq!(ReceiptIdentity::from(&matched), expected);
    let duplicate = journal
        .admit_prepared_hash_until(expected, hash, json!({"effect": "v2"}), deadline, |_| {
            applied.set(applied.get() + 1)
        })
        .unwrap();
    assert_eq!(ReceiptIdentity::from(&duplicate), expected);
    assert_eq!(applied.get(), 1);
    let other = json!({"operation": "turn.write", "pool_id": "a", "payload": {"k": 2}});
    assert!(matches!(
        journal.retry_until(id, &other, deadline),
        Err(PersistenceError::Conflict)
    ));
    let other_id = OperationId::new();
    let other_expected = journal.next_identity_until(other_id, deadline).unwrap();
    assert!(journal
        .admit_prepared_hash_until(other_expected, hash, json!([]), deadline, |_| {})
        .is_err());
    stop(&mut journal);
}

#[test]
fn prepared_hash_event_survives_restart_with_retry_identity() {
    let _isolation = super::serial();
    let root = tempdir();
    let mut journal = open(root.path());
    let id = OperationId::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let intent = json!({"operation": "turn.write", "pool_id": "a", "payload": {"k": 9}});
    let hash = mfn_core::v2::canonical_intent_hash(&intent).unwrap();
    let expected = journal.next_identity_until(id, deadline).unwrap();
    journal
        .admit_prepared_hash_until(expected, hash, json!({"effect": "v1"}), deadline, |_| {})
        .unwrap();
    stop(&mut journal);
    let mut hashes = Vec::new();
    let (mut reopened, _) =
        crate::Journal::open(root.path(), crate::JournalConfig::default(), |event| {
            hashes.push(event.intent_hash);
            Ok(())
        })
        .unwrap();
    assert_eq!(hashes, vec![hash]);
    let matched = reopened
        .retry_until(id, &intent, deadline)
        .unwrap()
        .unwrap();
    assert_eq!(ReceiptIdentity::from(&matched), expected);
    let other = json!({"operation": "turn.write", "pool_id": "a", "payload": {"k": 10}});
    assert!(matches!(
        reopened.retry_until(id, &other, deadline),
        Err(PersistenceError::Conflict)
    ));
    stop(&mut reopened);
}
