use super::{open, stop, submit};
use crate::{Journal, JournalConfig, PersistenceError};
use mfn_core::v2::{OperationId, ReceiptState};
use serde_json::json;
use std::{cell::Cell, time::Duration};

#[tokio::test]
async fn accepted_receipt_becomes_committed_after_the_durable_worker() {
    let _isolation = super::serial_async().await;
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    let receipt = submit(&journal, "memory");
    assert_eq!(receipt.state, ReceiptState::Accepted);
    let committed = journal
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(committed.state, ReceiptState::Committed);
    assert_eq!(journal.committed_sequence().unwrap(), receipt.sequence);
    stop(&mut journal);
}

#[test]
fn duplicate_intent_is_not_applied_again_even_when_effect_changes() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    let id = OperationId::new();
    let intent = json!({"content": "same intent"});
    let effects = Cell::new(0);
    let first = journal
        .admit(id, &intent, json!({"generated_at": 1}), |_| {
            effects.set(effects.get() + 1)
        })
        .unwrap();
    let duplicate = journal
        .admit(id, &intent, json!({"generated_at": 2}), |_| {
            effects.set(effects.get() + 1)
        })
        .unwrap();
    assert_eq!(first.operation_id, duplicate.operation_id);
    assert_eq!(first.sequence, duplicate.sequence);
    assert_eq!(effects.get(), 1);
    assert!(matches!(
        journal.admit(id, &json!({"content": "changed"}), json!({}), |_| {}),
        Err(PersistenceError::Conflict)
    ));
    stop(&mut journal);
}

#[test]
fn rejected_payloads_do_not_apply_or_consume_a_sequence() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    let touched = Cell::new(false);
    assert!(journal
        .admit(OperationId::new(), &json!([]), json!({}), |_| touched
            .set(true))
        .is_err());
    assert!(!touched.get());
    assert_eq!(submit(&journal, "first").sequence, 1);
    stop(&mut journal);
}

#[test]
fn receipts_survive_restart_and_forged_epochs_never_confirm() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut first = open(directory.path());
    let receipt = submit(&first, "restart");
    stop(&mut first);
    let mut restored = Vec::new();
    let (mut second, report) = Journal::open(directory.path(), JournalConfig::default(), |event| {
        restored.push(event.clone());
        Ok(())
    })
    .unwrap();
    assert_eq!(report.events_replayed, 1);
    assert_eq!(restored[0].receipt.state, ReceiptState::Committed);
    assert_eq!(
        second.status(receipt.operation_id).unwrap().unwrap().state,
        ReceiptState::Committed
    );
    assert_ne!(second.epoch, receipt.writer_epoch);
    assert_eq!(submit(&second, "next").sequence, 2);
    stop(&mut second);
}

#[test]
fn exclusive_lock_and_private_permissions_are_enforced() {
    let _isolation = super::serial();
    use std::os::unix::fs::PermissionsExt;
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    assert!(matches!(
        Journal::open(directory.path(), JournalConfig::default(), |_| Ok(())),
        Err(PersistenceError::Locked)
    ));
    let mode = std::fs::metadata(directory.path().join("journal.v2"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    stop(&mut journal);
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        Journal::open(directory.path(), JournalConfig::default(), |_| Ok(())),
        Err(PersistenceError::Config(_))
    ));
}

#[tokio::test]
async fn receipt_identity_not_sequence_alone_controls_commit_confirmation() {
    let _isolation = super::serial_async().await;
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    let mut forged = submit(&journal, "identity");
    forged.writer_epoch = uuid::Uuid::new_v4();
    assert_eq!(
        journal
            .await_commit(&forged, Duration::from_secs(1))
            .await
            .unwrap()
            .state,
        ReceiptState::Unknown
    );
    stop(&mut journal);
}
