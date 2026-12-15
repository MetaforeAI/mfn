//! The guarded forget the coordinator's expiry uses: `internal.context.inspect` proves
//! layer 4's evidence of a memory (every experience that named it, as an arrival or
//! as the memory an arrival follows), and `internal.context.forget` removes exactly
//! that evidence at its own journal position, applied at admission.
use super::*;
use crate::v2::{ForgetEvidence, StoreError};

fn proof(store: &CpeStore, value: u64) -> ForgetEvidence {
    ForgetEvidence {
        memory_id: id(value),
        guard: store.inspect_evidence("a", id(value), deadline()).unwrap(),
    }
}

#[test]
fn evidence_hash_matches_independent_binary_fixture_and_authenticates_all_identity_fields() {
    #[derive(serde::Deserialize)]
    struct Fixture {
        store_generation: uuid::Uuid,
        pool: String,
        memory_id: MemoryId,
        receipts: Vec<mfn_core::v2::ReceiptIdentity>,
        expected: [u8; 32],
        empty: [u8; 32],
    }
    let fixture: Fixture =
        serde_json::from_str(include_str!("fixtures/evidence-sha256.json")).unwrap();
    let make = || {
        crate::v2::evidence::Hasher::new(fixture.store_generation, &fixture.pool, fixture.memory_id)
    };
    assert_eq!(make().finish().evidence_sha256, fixture.empty);
    let mut hasher = make();
    for receipt in &fixture.receipts {
        hasher.receipt(*receipt).unwrap();
    }
    let guard = hasher.finish();
    assert_eq!(guard.evidence_sha256, fixture.expected);
    assert_eq!(guard.evidence_count, 2);
    let mut changed = fixture.receipts[0];
    changed.writer_epoch = uuid::Uuid::new_v4();
    let mut hasher = make();
    hasher.receipt(changed).unwrap();
    hasher.receipt(fixture.receipts[1]).unwrap();
    assert_ne!(hasher.finish().evidence_sha256, fixture.expected);
}

#[tokio::test]
async fn evidence_counts_each_experience_that_named_the_memory_once() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1, 2], &[], t).await;
    arrive(&store, "s", &[3], &[1], t).await;
    arrive(&store, "s", &[4], &[], t).await;
    assert_eq!(proof(&store, 1).guard.evidence_count, 2);
    assert_eq!(proof(&store, 2).guard.evidence_count, 1);
    assert_eq!(proof(&store, 4).guard.evidence_count, 1);
    assert_eq!(proof(&store, 9).guard.evidence_count, 0);
    stop(&mut store);
}

#[tokio::test]
async fn stale_or_forged_proofs_never_admit_a_delete() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    arrive(&store, "s", &[1], &[], epoch()).await;
    let stale = proof(&store, 1);
    arrive(&store, "other", &[2], &[1], epoch()).await;
    let operation = OperationId::new();
    assert!(matches!(
        store.admit_forget_evidence("a", stale, operation, deadline()),
        Err(StoreError::EvidenceChanged)
    ));
    assert!(store.journal.status(operation).unwrap().is_none());
    let mut forged = proof(&store, 1);
    forged.guard.evidence_sha256[0] ^= 1;
    assert!(matches!(
        store.admit_forget_evidence("a", forged, OperationId::new(), deadline()),
        Err(StoreError::EvidenceChanged)
    ));
    let mut wrong_generation = proof(&store, 1);
    wrong_generation.guard.store_generation = uuid::Uuid::new_v4();
    assert!(store
        .admit_forget_evidence("a", wrong_generation, OperationId::new(), deadline())
        .is_err());
    assert_eq!(store.stats().transitions, 1);
    stop(&mut store);
}

#[tokio::test]
async fn a_committed_forget_removes_rows_and_transitions_and_keeps_newer_ones() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    let request = proof(&store, 1);
    let operation = OperationId::new();
    let receipt = store
        .admit_forget_evidence("a", request.clone(), operation, deadline())
        .unwrap();
    arrive(&store, "s", &[3], &[1], t + 2 * SECOND).await;
    commit(&store, receipt.clone()).await;
    let late = t + 3600 * SECOND;
    assert_eq!(successors(&activate(&store, None, &[(1, 1.0)], late)), [3]);
    let stats = store.stats();
    assert_eq!((stats.rows, stats.transitions, stats.memories), (2, 1, 3));
    assert_eq!(
        store
            .admit_forget_evidence("a", request, operation, deadline())
            .unwrap()
            .sequence,
        receipt.sequence,
        "the original retry deletes nothing newer"
    );
    assert_eq!(store.stats().transitions, 1);
    assert_consistent(&store);
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    assert_eq!(successors(&activate(&store, None, &[(1, 1.0)], late)), [3]);
    stop(&mut store);
}

/// Like `memory.delete`, the forget changes the state it is admitted into, so the
/// reads after it and every later admission see it before it commits.
#[tokio::test]
async fn a_forget_applies_at_admission_and_reads_serve_it_at_once() {
    let root = directory();
    let config = StoreConfig {
        journal: mfn_persistence::JournalConfig {
            group_delay: Duration::from_secs(1),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut store = CpeStore::open(root.path(), config).unwrap().0;
    create(&store, "a", 10).await;
    arrive(&store, "s", &[1], &[], epoch()).await;
    arrive(&store, "s", &[2], &[1], epoch() + SECOND).await;
    let receipt = store
        .admit_forget_evidence("a", proof(&store, 1), OperationId::new(), deadline())
        .unwrap();
    assert_eq!(receipt.state, ReceiptState::Accepted);
    assert_eq!(store.stats().rows, 1);
    let read = store.activate("a", &query(None, &[(1, 1.0)], epoch(), 4), deadline());
    assert!(read.unwrap().successors.is_empty());
    assert_eq!(proof(&store, 1).guard.evidence_count, 0);
    commit(&store, receipt).await;
    assert_eq!(store.stats().rows, 1);
    stop(&mut store);
}

#[tokio::test]
async fn empty_evidence_gets_a_real_durable_receipt() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let request = proof(&store, 1);
    assert_eq!(request.guard.evidence_count, 0);
    let operation = OperationId::new();
    let receipt = store
        .admit_forget_evidence("a", request.clone(), operation, deadline())
        .unwrap();
    let receipt = commit(&store, receipt).await;
    store.flush(Duration::from_secs(5)).await.unwrap();
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    assert_eq!(
        store
            .admit_forget_evidence("a", request, operation, deadline())
            .unwrap(),
        receipt
    );
    stop(&mut store);
}

/// A proof is spent by the forget it admits: the same proof under a new operation ID
/// no longer equals the evidence at its own position and is refused, while a retry of
/// the original operation returns the original receipt.
#[tokio::test]
async fn a_spent_proof_is_refused_and_the_original_retry_is_answered() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    arrive(&store, "s", &[1], &[], epoch()).await;
    let request = proof(&store, 1);
    let operation = OperationId::new();
    let receipt = store
        .admit_forget_evidence("a", request.clone(), operation, deadline())
        .unwrap();
    let again = OperationId::new();
    assert!(matches!(
        store.admit_forget_evidence("a", request.clone(), again, deadline()),
        Err(StoreError::EvidenceChanged)
    ));
    assert!(store.journal.status(again).unwrap().is_none());
    let retry = store.admit_forget_evidence("a", request, operation, deadline());
    assert_eq!(retry.unwrap().sequence, receipt.sequence);
    commit(&store, receipt).await;
    assert_eq!(store.stats().rows, 0);
    stop(&mut store);
}
