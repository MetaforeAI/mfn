use super::{checkpoint, open};
use crate::{
    tests::{stop, submit},
    PersistenceError,
};
use std::time::Duration;
use uuid::Uuid;

#[tokio::test]
async fn durable_pin_survives_restart_and_blocks_compaction_until_exact_release() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    submit(&journal, "preserved");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let id = Uuid::new_v4();
    let lease = journal.pin_checkpoint(id).unwrap();
    let path = lease.manifest.body.sealed_segments[0].file.path.clone();
    let header = lease.active_file.path.clone();
    assert_eq!(journal.pin_checkpoint(id).unwrap().sha256, lease.sha256);
    checkpoint(&journal, root.path());
    assert!(root.path().join(&path).exists());
    stop(&mut journal);
    let (mut journal, rows, _) = open(root.path());
    assert!(rows.contains_key("preserved"));
    assert_eq!(journal.pin_checkpoint(id).unwrap().sha256, lease.sha256);
    journal.release_checkpoint(id).unwrap();
    journal.release_checkpoint(id).unwrap();
    assert!(!root.path().join(path).exists());
    assert!(!root.path().join(header).exists());
    stop(&mut journal);
}

#[test]
fn one_hundred_twenty_eight_leases_are_a_hard_bound_not_an_eviction_policy() {
    let _isolation = crate::tests::serial();
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    let mut leases = Vec::new();
    for _ in 0..128 {
        leases.push(journal.pin_checkpoint(Uuid::new_v4()).unwrap());
    }
    assert!(matches!(
        journal.pin_checkpoint(Uuid::new_v4()),
        Err(PersistenceError::PinCapacity)
    ));
    for lease in leases {
        assert_eq!(
            journal.pin_checkpoint(lease.lease_id).unwrap().sha256,
            lease.sha256
        );
        journal.release_checkpoint(lease.lease_id).unwrap();
    }
    stop(&mut journal);
}

#[tokio::test]
async fn pinned_empty_active_header_is_immutable_while_serving_continues() {
    let _isolation = crate::tests::serial_async().await;
    let root = crate::tests::tempdir();
    let (mut journal, _, _) = open(root.path());
    let lease = journal.pin_checkpoint(Uuid::new_v4()).unwrap();
    submit(&journal, "later");
    journal.flush(Duration::from_secs(5)).await.unwrap();
    let actual = crate::manifest::digest_file(root.path(), &lease.active_file.path).unwrap();
    assert_eq!(actual, lease.active_file);
    assert_eq!(actual.bytes, 24);
    journal.release_checkpoint(lease.lease_id).unwrap();
    stop(&mut journal);
}
