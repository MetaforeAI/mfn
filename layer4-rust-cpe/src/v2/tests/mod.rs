mod activation;
mod admission;
mod context;
mod corruption;
mod differential;
mod experience;
mod forgetting;
mod guarded_forget;
mod guarded_forget_recovery;
mod journal_order;
mod learning_control;
mod path;
mod prefix;
mod qualified_audit;
mod recovery;
mod replica;

use super::{
    activation::{Activation, Active, ContextActivate},
    CpeStore, ExperienceObserve, StoreConfig,
};
use mfn_core::v2::{
    payload::{PoolPut, SessionKind, TurnSession},
    MemoryId, OperationId, Receipt, ReceiptState,
};
use std::{
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

pub(super) const SECOND: u64 = 1_000_000;

pub(super) fn directory() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    directory
}

fn open(path: &std::path::Path) -> CpeStore {
    CpeStore::open(path, StoreConfig::default()).unwrap().0
}
fn stop(store: &mut CpeStore) {
    store.shutdown(Duration::from_secs(5)).unwrap();
}
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}
fn id(value: u64) -> MemoryId {
    MemoryId::new(value).unwrap()
}
fn ids(values: &[u64]) -> Vec<MemoryId> {
    values.iter().copied().map(id).collect()
}
/// An hour ago: every test time is this plus an offset, well inside the clock rule.
fn epoch() -> u64 {
    mfn_core::current_timestamp() - 3600 * SECOND
}
fn session(name: &str) -> TurnSession {
    TurnSession {
        kind: SessionKind::Chat,
        id: name.into(),
    }
}
fn experience(name: &str, arrived: &[u64], previous: &[u64], at_us: u64) -> ExperienceObserve {
    ExperienceObserve {
        occurred_at_us: at_us,
        session: session(name),
        arrived: ids(arrived),
        previous: ids(previous),
        fired: Vec::new(),
        subjects: Vec::new(),
    }
}

async fn commit(store: &CpeStore, receipt: Receipt) -> Receipt {
    let receipt = store
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(receipt.state, ReceiptState::Committed);
    receipt
}
async fn create(store: &CpeStore, name: &str, capacity: usize) {
    let pool = PoolPut {
        vector_space: None,
        capacity,
    };
    let receipt = store
        .admit_pool_put(name, pool, OperationId::new())
        .unwrap();
    commit(store, receipt).await;
}
/// One experience in pool "a", committed.
async fn arrive(
    store: &CpeStore,
    name: &str,
    arrived: &[u64],
    previous: &[u64],
    at_us: u64,
) -> Receipt {
    let observe = experience(name, arrived, previous, at_us);
    let receipt = store
        .admit_experience("a", &observe, OperationId::new(), deadline())
        .unwrap();
    commit(store, receipt).await
}
async fn forget(store: &CpeStore, value: u64) {
    let receipt = store
        .admit_memory_delete("a", id(value), OperationId::new())
        .unwrap();
    commit(store, receipt).await;
}
fn query(name: Option<&str>, active: &[(u64, f64)], now_us: u64, top_k: usize) -> ContextActivate {
    let active = active.iter().map(|&(memory, weight)| Active {
        memory_id: id(memory),
        weight,
    });
    ContextActivate {
        session: session(name.unwrap_or("reader")),
        active: active.collect(),
        context: Vec::new(),
        now_us,
        top_k,
    }
}
fn query_with_context(
    name: Option<&str>,
    active: &[(u64, f64)],
    context: &[&[(u64, f64)]],
    now_us: u64,
    top_k: usize,
) -> ContextActivate {
    let mut request = query(name, active, now_us, top_k);
    request.context = context
        .iter()
        .map(|position| {
            position
                .iter()
                .map(|&(memory, weight)| Active {
                    memory_id: id(memory),
                    weight,
                })
                .collect()
        })
        .collect();
    request
}
fn activate(
    store: &CpeStore,
    name: Option<&str>,
    active: &[(u64, f64)],
    now_us: u64,
) -> Activation {
    store
        .activate("a", &query(name, active, now_us, 64), deadline())
        .unwrap()
}
fn activate_with_context(
    store: &CpeStore,
    name: Option<&str>,
    active: &[(u64, f64)],
    context: &[&[(u64, f64)]],
    now_us: u64,
) -> Activation {
    store
        .activate(
            "a",
            &query_with_context(name, active, context, now_us, 64),
            deadline(),
        )
        .unwrap()
}
fn successors(result: &Activation) -> Vec<u64> {
    result
        .successors
        .iter()
        .map(|successor| successor.memory_id.get())
        .collect()
}
/// The charged bytes and every derived count equal a recount from the maps.
fn assert_consistent(store: &CpeStore) {
    let state = store.state.read();
    assert_eq!(state.bytes, state.recount());
    for pool in state.pools.values() {
        assert_eq!(pool.graph.counts(), pool.graph.recount());
        assert_eq!(pool.graph.session_rows(), pool.graph.rows());
    }
}
