use super::{open, stop, submit};
use crate::PersistenceError;
use mfn_core::v2::OperationId;
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn paused_admission_still_drains_to_a_fixed_committed_barrier() {
    let _isolation = super::serial_async().await;
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    let first = submit(&journal, "barrier");
    journal.pause_writes().unwrap();
    assert!(!journal.healthy());
    assert!(matches!(
        journal.admit(OperationId::new(), &json!({}), json!({}), |_| {}),
        Err(PersistenceError::Paused)
    ));
    let boundary = journal.flush(Duration::from_secs(5)).await.unwrap();
    assert_eq!(boundary.store_generation, first.store_generation);
    assert_eq!(boundary.sequence, first.sequence);
    journal.resume_writes().unwrap();
    assert!(journal.healthy());
    assert_eq!(submit(&journal, "after").sequence, 2);
    stop(&mut journal);
    assert!(journal.resume_writes().is_err());
}
