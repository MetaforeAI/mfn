mod admission;
mod bounds;
mod corruption;
mod eviction;
mod journal_bounds;
mod recovery;

use super::{
    shape::{CompleteRequest, CompleteResponse, Edge, EdgeKind, ObserveRequest},
    PsrStore, StoreConfig,
};
use mfn_core::v2::{payload::PoolPut, OperationId, Receipt, VectorMode, VectorSpace};
use std::{
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

fn directory() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    temp
}

fn open(path: &std::path::Path) -> PsrStore {
    PsrStore::open(path, StoreConfig::default()).unwrap().0
}

fn stop(store: &mut PsrStore) {
    store.shutdown(Duration::from_secs(5)).unwrap();
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn pool(capacity: usize) -> PoolPut {
    PoolPut {
        capacity,
        vector_space: Some(VectorSpace {
            id: "psr-test".into(),
            dimensions: 2,
            mode: VectorMode::Caller,
        }),
    }
}

fn create(store: &PsrStore, name: &str) {
    store
        .admit_pool_put(name, pool(16), OperationId::new())
        .unwrap();
}

fn edge(from: u16, to: u16, kind: EdgeKind) -> Edge {
    Edge { from, to, kind }
}

fn square_obs(at: u64) -> ObserveRequest {
    ObserveRequest {
        occurred_at_us: at,
        node_count: 4,
        edges: vec![
            edge(0, 1, EdgeKind::Then),
            edge(1, 2, EdgeKind::Then),
            edge(2, 3, EdgeKind::Then),
            edge(0, 3, EdgeKind::Together),
        ],
        extends: 1,
    }
}

fn zigzag_obs(at: u64) -> ObserveRequest {
    ObserveRequest {
        occurred_at_us: at,
        node_count: 4,
        edges: vec![
            edge(0, 1, EdgeKind::Then),
            edge(1, 2, EdgeKind::Then),
            edge(2, 3, EdgeKind::Then),
        ],
        extends: 1,
    }
}

fn triangle_obs(at: u64) -> ObserveRequest {
    ObserveRequest {
        occurred_at_us: at,
        node_count: 3,
        edges: vec![
            edge(0, 1, EdgeKind::Then),
            edge(1, 2, EdgeKind::Then),
            edge(0, 2, EdgeKind::Together),
        ],
        extends: 1,
    }
}

fn square_vs_zigzag_query(top_k: usize) -> CompleteRequest {
    CompleteRequest {
        context_count: 3,
        candidate_count: 2,
        edges: vec![
            edge(0, 1, EdgeKind::Then),
            edge(1, 2, EdgeKind::Then),
            edge(2, 3, EdgeKind::Then),
            edge(0, 3, EdgeKind::Together),
            edge(2, 4, EdgeKind::Then),
        ],
        top_k,
    }
}

fn observe(store: &PsrStore, name: &str, request: &ObserveRequest) -> Receipt {
    store
        .admit_observe_until(name, request, OperationId::new(), deadline())
        .unwrap()
}

fn complete(store: &PsrStore, name: &str, request: &CompleteRequest) -> CompleteResponse {
    store.complete_until(name, request, deadline()).unwrap()
}

async fn committed(store: &PsrStore, receipt: &Receipt) {
    assert_eq!(
        store
            .await_commit(receipt, Duration::from_secs(5))
            .await
            .unwrap()
            .state,
        mfn_core::v2::ReceiptState::Committed
    );
}

/// Seeds pool `name` with 6 squares and 2 open zig-zags.
async fn seed_square_and_zigzag(store: &PsrStore, name: &str) {
    for at in 0..6 {
        observe(store, name, &square_obs(100 + at));
    }
    for at in 6..8 {
        let receipt = observe(store, name, &zigzag_obs(100 + at));
        committed(store, &receipt).await;
    }
}

/// Generates a unique `k = 4` shape observation for `idx` in `0..262_144`.
fn unique_k4_obs(idx: u32, at: u64) -> ObserveRequest {
    let mut edges = Vec::new();
    for b in 1..4u16 {
        for a in 0..b {
            let shift = 3 * (usize::from(b) * usize::from(b - 1) / 2 + usize::from(a));
            if (idx >> shift) & 1 != 0 {
                edges.push(edge(a, b, EdgeKind::Then));
            }
            if (idx >> (shift + 1)) & 1 != 0 {
                edges.push(edge(b, a, EdgeKind::Then));
            }
            if (idx >> (shift + 2)) & 1 != 0 {
                edges.push(edge(a, b, EdgeKind::Together));
            }
        }
    }
    edges.push(edge(3, 4, EdgeKind::Then));
    edges.push(edge(0, 4, EdgeKind::Together));
    ObserveRequest {
        occurred_at_us: at,
        node_count: 5,
        edges,
        extends: 1,
    }
}
