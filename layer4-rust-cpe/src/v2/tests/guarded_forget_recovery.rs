use super::*;
use crate::v2::{effect, ForgetEvidence, StoreError};
use std::path::Path;

fn request(store: &CpeStore) -> ForgetEvidence {
    ForgetEvidence {
        memory_id: id(1),
        guard: store.inspect_evidence("a", id(1), deadline()).unwrap(),
    }
}

fn reopen(path: &Path) -> CpeStore {
    let until = deadline();
    loop {
        match CpeStore::open(path, Default::default()) {
            Ok((store, _)) => return store,
            Err(StoreError::Persistence(mfn_persistence::PersistenceError::Locked))
                if Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            _ => panic!("canonical CPE recovery failed"),
        }
    }
}

#[tokio::test]
async fn a_committed_forget_recovers_after_an_unclean_stop() {
    let root = directory();
    let store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    let forget = request(&store);
    let operation = OperationId::new();
    let admitted = store
        .admit_forget_evidence("a", forget.clone(), operation, deadline())
        .unwrap();
    let receipt = commit(&store, admitted).await;
    let stats = store.stats();
    assert_eq!((stats.rows, stats.transitions, stats.memories), (1, 0, 1));
    drop(store); // Deliberately NOT a clean shutdown.
    let mut store = reopen(root.path());
    let stats = store.stats();
    assert_eq!((stats.rows, stats.transitions, stats.memories), (1, 0, 1));
    assert_eq!(
        store
            .admit_forget_evidence("a", forget, operation, deadline())
            .unwrap(),
        receipt
    );
    store.checkpoint().unwrap();
    stop(&mut store);
}

#[tokio::test]
async fn a_checkpoint_guard_reduction_keeps_rows_newer_than_the_forget() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    let receipt = store
        .admit_forget_evidence("a", request(&store), OperationId::new(), deadline())
        .unwrap();
    let observe = experience("s", &[1, 2], &[], t + SECOND);
    let later = store
        .admit_experience("a", &observe, OperationId::new(), deadline())
        .unwrap();
    commit(&store, later.clone()).await;
    let newer = store.state.read().pools["a"]
        .graph
        .rows_of(id(1))
        .last()
        .unwrap();
    assert_eq!(newer.0, later.sequence);
    let replayed = store.state.read().pools["a"]
        .graph
        .row(newer)
        .unwrap()
        .receipt;
    checkpoint_with_newer_rows(&store, root.path(), receipt.sequence, replayed, t + SECOND);
    stop(&mut store);
    store = open(root.path());
    let stats = store.stats();
    assert_eq!(
        (stats.rows, stats.transitions),
        (2, 1),
        "the newer 1 -> 2 survives"
    );
    stop(&mut store);
}

/// A checkpoint in which the newer experience's rows are already present when the
/// forget is applied.
fn checkpoint_with_newer_rows(
    store: &CpeStore,
    path: &Path,
    forget_at: u64,
    newer: mfn_core::v2::ReceiptIdentity,
    occurred_at_us: u64,
) {
    let experience = crate::v2::experience::Experience {
        session: session("s"),
        occurred_at_us,
        arrived: ids(&[1, 2]),
        follows: None,
        receipt: newer,
    };
    store
        .journal
        .checkpoint_until(path, deadline(), |txn, event| {
            if event.receipt.sequence == forget_at {
                for row in effect::rows_of("a", &experience) {
                    crate::v2::checkpoint::put(txn, &row)?;
                }
            }
            crate::v2::checkpoint::apply(txn, event, deadline())
        })
        .unwrap();
}

/// A forget is applied when it is admitted: a pause after it (which stops admission,
/// not the writer) finds it applied and lets it commit, and a clean shutdown keeps
/// one admitted just before it.
#[tokio::test]
async fn an_admitted_forget_holds_through_a_pause_and_a_clean_shutdown() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    arrive(&store, "s", &[1], &[], epoch()).await;
    let first = store
        .admit_forget_evidence("a", request(&store), OperationId::new(), deadline())
        .unwrap();
    store.pause_writes_until(deadline()).unwrap();
    assert_eq!(store.stats().rows, 0);
    commit(&store, first).await;
    store.resume_writes_until(deadline()).unwrap();
    arrive(&store, "s", &[1], &[], epoch()).await;
    store
        .admit_forget_evidence("a", request(&store), OperationId::new(), deadline())
        .unwrap();
    stop(&mut store);
    store = open(root.path());
    assert_eq!(store.stats().rows, 0);
    stop(&mut store);
}
