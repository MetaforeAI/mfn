//! A guarded forget takes effect at its own journal position, live as on replay:
//! whatever is admitted after it, the live state equals the state recovered from the
//! files, and nothing leaves the layer refusing later requests.
use super::replica::{assert_replays, view, view_of_copy};
use super::*;
use crate::v2::{effect::Effect, ForgetEvidence, StoreError};

fn proof(store: &CpeStore, value: u64) -> ForgetEvidence {
    ForgetEvidence {
        memory_id: id(value),
        guard: store.inspect_evidence("a", id(value), deadline()).unwrap(),
    }
}

async fn guarded(store: &CpeStore, request: ForgetEvidence) -> Receipt {
    let receipt = store
        .admit_forget_evidence("a", request, OperationId::new(), deadline())
        .unwrap();
    commit(store, receipt).await
}

/// Memory 2 followed memory 1. A guarded forget of 1 is committed; then 2 is
/// deleted. The forget's guard held at its own position, so it removes 1's
/// evidence, the delete removes 2's, and the layer keeps serving.
#[tokio::test]
async fn a_delete_of_the_follower_after_a_committed_guarded_forget_leaves_the_layer_serving() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    let request = proof(&store, 1);
    assert_eq!(request.guard.evidence_count, 2);
    guarded(&store, request).await;
    forget(&store, 2).await;
    let flushed = store.flush(Duration::from_secs(5)).await;
    assert!(flushed.is_ok(), "the forget applies: {flushed:?}");
    assert!(store.healthy(), "the layer is healthy");
    assert_eq!(store.stats().rows, 0, "1's row and 2's row are gone");
    let later = experience("s", &[3], &[], t + 2 * SECOND);
    let later = store.admit_experience("a", &later, OperationId::new(), deadline());
    assert!(later.is_ok(), "a later write is served: {later:?}");
    commit(&store, later.unwrap()).await;
    let read = store.activate(
        "a",
        &query(None, &[(3, 1.0)], t + 3 * SECOND, 4),
        deadline(),
    );
    assert!(read.is_ok(), "a later read is served: {read:?}");
    assert_eq!(store.stats().rows, 1);
    assert_replays(&store, root.path(), t + 3600 * SECOND, "follower deleted").await;
    stop(&mut store);
}

/// The same history with the forget and the delete admitted before either commits,
/// the files copied once both are committed: the store opened from them equals the
/// live one.
#[tokio::test]
async fn the_history_of_a_deleted_follower_replays_to_the_live_state() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    let request = proof(&store, 1);
    let receipt = store
        .admit_forget_evidence("a", request, OperationId::new(), deadline())
        .unwrap();
    let delete = store
        .admit_memory_delete("a", id(2), OperationId::new())
        .unwrap();
    commit(&store, receipt).await;
    commit(&store, delete).await;
    let now = t + 3600 * SECOND;
    let replayed = view_of_copy(root.path(), now);
    assert!(store.healthy(), "the live layer is healthy");
    assert_eq!(
        view(&store, now),
        replayed,
        "live equals the replayed files"
    );
    assert_eq!(store.stats().rows, 0);
    assert_replays(&store, root.path(), now, "uncommitted then committed").await;
    stop(&mut store);
}

/// Proofs of 1 and 2 taken together; 2 is forgotten first. That removes 2's row,
/// which was part of 1's evidence (2 followed 1), so at the position of a forget of
/// 1 the older proof no longer matches: it is refused before journal admission, and
/// a fresh proof forgets 1.
#[tokio::test]
async fn proofs_taken_together_are_judged_at_their_own_positions() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    let (first, second) = (proof(&store, 1), proof(&store, 2));
    let unawaited = store
        .admit_forget_evidence("a", second, OperationId::new(), deadline())
        .unwrap();
    let operation = OperationId::new();
    let stale = store.admit_forget_evidence("a", first, operation, deadline());
    assert!(
        matches!(stale, Err(StoreError::EvidenceChanged)),
        "{stale:?}"
    );
    assert!(store.journal.status(operation).unwrap().is_none());
    commit(&store, unawaited).await;
    assert_eq!(proof(&store, 1).guard.evidence_count, 1);
    guarded(&store, proof(&store, 1)).await;
    assert_eq!(store.stats().rows, 0);
    assert_replays(&store, root.path(), t + 3600 * SECOND, "two proofs").await;
    stop(&mut store);
}

/// Journals a guarded forget directly, as no admission of this layer would: its
/// guard is not the memory's evidence at its own position.
async fn journal_unmatched(store: &CpeStore, request: ForgetEvidence) {
    let operation = OperationId::new();
    let origin = store
        .journal
        .next_identity_until(operation, deadline())
        .unwrap();
    let effect = Effect::GuardedForget {
        pool_id: "a".into(),
        guard: request.guard,
        receipt: origin,
    };
    let intent = serde_json::json!({"operation": "internal.context.forget", "pool_id": "a"});
    let payload = effect.encode().unwrap();
    let receipt = store
        .journal
        .admit_prepared_until(origin, &intent, payload, deadline(), |_| {})
        .unwrap();
    commit(store, receipt).await;
}

/// A journalled guarded forget whose guard does not equal the evidence at its own
/// position removes nothing, the same way when the journal is replayed into memory
/// and when a checkpoint is built from it; the store opens and serves.
#[tokio::test]
async fn an_unmatched_guard_at_its_own_position_removes_nothing_on_replay_and_in_a_checkpoint() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    let stale = proof(&store, 1);
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    journal_unmatched(&store, stale).await;
    let empty = crate::v2::evidence::Hasher::new(store.generation, "a", id(1)).finish();
    let forged = ForgetEvidence {
        memory_id: id(1),
        guard: empty,
    };
    journal_unmatched(&store, forged).await;
    assert_eq!(store.stats().rows, 2);
    let now = t + 3600 * SECOND;
    assert_eq!(view_of_copy(root.path(), now), view(&store, now));
    assert_replays(&store, root.path(), now, "unmatched guards").await;
    stop(&mut store);
    store = open(root.path());
    assert_eq!(
        store.stats().rows,
        2,
        "nothing removed after the checkpoint"
    );
    stop(&mut store);
}
