#![allow(dead_code)]
use layer4_cpe::v2::{Active, ContextActivate, CpeStore, ExperienceObserve, StoreConfig};
use mfn_core::v2::{
    payload::{PoolPut, SessionKind, TurnSession},
    MemoryId, OperationId, Receipt, ReceiptState,
};
use std::{
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

pub fn directory() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    root
}
pub fn open(path: &std::path::Path) -> CpeStore {
    CpeStore::open(path, StoreConfig::default()).unwrap().0
}
pub fn stop(store: &mut CpeStore) {
    store.shutdown(Duration::from_secs(5)).unwrap();
}
pub fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}
fn ids(values: &[u64]) -> Vec<MemoryId> {
    values
        .iter()
        .map(|&value| MemoryId::new(value).unwrap())
        .collect()
}
pub async fn commit(store: &CpeStore, receipt: Receipt) {
    let committed = store
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(committed.state, ReceiptState::Committed);
}
pub async fn create(store: &CpeStore, capacity: usize) {
    let pool = PoolPut {
        capacity,
        vector_space: None,
    };
    let receipt = store.admit_pool_put("a", pool, OperationId::new()).unwrap();
    commit(store, receipt).await;
}
pub fn experience(session: &str, arrived: &[u64], previous: &[u64]) -> ExperienceObserve {
    ExperienceObserve {
        occurred_at_us: mfn_core::current_timestamp(),
        session: TurnSession {
            kind: SessionKind::Chat,
            id: session.into(),
        },
        arrived: ids(arrived),
        previous: ids(previous),
        fired: Vec::new(),
        subjects: Vec::new(),
    }
}
pub async fn arrive(store: &CpeStore, session: &str, arrived: &[u64], previous: &[u64]) {
    let observe = experience(session, arrived, previous);
    let receipt = store
        .admit_experience("a", &observe, OperationId::new(), deadline())
        .unwrap();
    commit(store, receipt).await;
}
pub async fn forget(store: &CpeStore, value: u64) {
    let receipt = store
        .admit_memory_delete("a", MemoryId::new(value).unwrap(), OperationId::new())
        .unwrap();
    commit(store, receipt).await;
}
/// The memories that follow `value`, in rank order.
pub fn follow(store: &CpeStore, session: Option<&str>, value: u64) -> Vec<u64> {
    let query = ContextActivate {
        session: TurnSession {
            kind: SessionKind::Chat,
            id: session.unwrap_or("reader").into(),
        },
        active: vec![Active {
            memory_id: MemoryId::new(value).unwrap(),
            weight: 1.0,
        }],
        context: Vec::new(),
        now_us: mfn_core::current_timestamp(),
        top_k: 16,
    };
    let result = store.activate("a", &query, deadline()).unwrap();
    result
        .successors
        .iter()
        .map(|s| s.memory_id.get())
        .collect()
}
