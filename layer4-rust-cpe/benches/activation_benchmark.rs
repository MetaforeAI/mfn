//! `internal.context.activate` over a real committed mapping; no theoretical throughput/RSS.
use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion};
use layer4_cpe::v2::{Active, ContextActivate, CpeStore, ExperienceObserve, StoreConfig};
use mfn_core::v2::{
    payload::{PoolPut, SessionKind, TurnSession},
    MemoryId, OperationId,
};
use std::{
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

struct Fixture {
    store: CpeStore,
    runtime: Option<tokio::runtime::Runtime>,
    _directory: tempfile::TempDir,
}

fn session(index: usize) -> TurnSession {
    TurnSession {
        kind: SessionKind::Chat,
        id: format!("benchmark-{}", index % 16),
    }
}

fn trained(history: usize) -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (store, _) = CpeStore::open(
        &directory.path().join("layer4"),
        StoreConfig {
            engine_root: Some(directory.path().into()),
            ..Default::default()
        },
    )
    .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let pool = PoolPut {
        capacity: history,
        vector_space: None,
    };
    let receipt = store
        .admit_pool_put("benchmark", pool, OperationId::new())
        .unwrap();
    runtime
        .block_on(store.await_commit(&receipt, Duration::from_secs(5)))
        .unwrap();
    populate(&store, &runtime, history);
    Fixture {
        store,
        runtime: Some(runtime),
        _directory: directory,
    }
}

/// Memory 100 + (i mod 3) arrives in experience i, following the one before it in
/// its session: 100 -> 101 -> 102 -> 100 recur in every session.
fn populate(store: &CpeStore, runtime: &tokio::runtime::Runtime, history: usize) {
    let now = mfn_core::current_timestamp();
    for index in 0..history {
        let memory = MemoryId::new(100 + (index % 3) as u64).unwrap();
        let previous =
            (index >= 16).then(|| MemoryId::new(100 + ((index - 16) % 3) as u64).unwrap());
        let observe = ExperienceObserve {
            occurred_at_us: now - (history - index) as u64,
            session: session(index),
            arrived: vec![memory],
            previous: previous.into_iter().filter(|p| *p != memory).collect(),
            fired: Vec::new(),
            subjects: Vec::new(),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        store
            .admit_experience("benchmark", &observe, OperationId::new(), deadline)
            .unwrap();
        if index % 128 == 127 {
            runtime
                .block_on(store.flush(Duration::from_secs(5)))
                .unwrap();
        }
    }
    runtime
        .block_on(store.flush(Duration::from_secs(5)))
        .unwrap();
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let drained = self.store.shutdown(Duration::from_secs(5));
        self.runtime
            .take()
            .unwrap()
            .shutdown_timeout(Duration::from_secs(1));
        if !std::thread::panicking() {
            drained.unwrap();
        }
    }
}

fn benchmark_activation(c: &mut Criterion) {
    let mut group = c.benchmark_group("actual_committed_cpe_activation");
    for history in [100, 1000, 10_000] {
        let fixture = trained(history);
        let query = ContextActivate {
            session: session(0),
            active: vec![Active {
                memory_id: MemoryId::new(100).unwrap(),
                weight: 1.0,
            }],
            context: Vec::new(),
            now_us: mfn_core::current_timestamp(),
            top_k: 10,
        };
        let deadline = || Instant::now() + Duration::from_secs(5);
        let result = fixture
            .store
            .activate("benchmark", &query, deadline())
            .unwrap();
        assert!(result
            .successors
            .iter()
            .any(|successor| successor.memory_id.get() == 101));
        group.bench_with_input(BenchmarkId::from_parameter(history), &history, |b, _| {
            b.iter(|| {
                black_box(
                    fixture
                        .store
                        .activate("benchmark", black_box(&query), deadline())
                        .unwrap(),
                )
            });
        });
    }
    group.finish();
}

criterion_group!(benches, benchmark_activation);
criterion_main!(benches);
