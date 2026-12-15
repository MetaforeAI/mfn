//! Layer 2's learned mapping through its own dispatch: durable, crash-safe,
//! idempotent, charged, warmed, and read by activation.
mod associative;
mod budget;
pub(super) mod crash;
mod directions;
mod discard;
mod durability;
mod held;
mod provisional;
mod refusals;
mod reset;

use crate::v2::mapping::Stream;
use crate::v2::{Dispatcher, DsrStore, StoreConfig};
use mfn_binary_protocol::v2::{Request, Response, Status};
use mfn_core::v2::{DsrMapping, DsrMappingMismatch, Durability, OperationId};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) const DIMENSIONS: usize = 24;
pub(super) const VARIANTS: [DsrMapping; 2] = [DsrMapping::Grown, DsrMapping::Sparse];

pub(super) struct Engine {
    pub store: Arc<DsrStore>,
    pub dispatch: Arc<Dispatcher>,
}

pub(super) fn request(operation: &str, pool: Option<&str>, payload: Value) -> Request {
    let mutation = !matches!(
        operation,
        "internal.mapping.activate"
            | "internal.mapping.warm"
            | "stats.get"
            | "health.get"
            | "pool.get"
    );
    Request {
        version: 2,
        request_id: "mapping".into(),
        operation: operation.into(),
        pool_id: pool.map(Into::into),
        payload,
        timeout_ms: Some(20_000),
        operation_id: mutation.then(OperationId::new),
        durability: mutation.then_some(Durability::Committed),
    }
}

/// A store opened with `mapping` and `mismatch`, or why it would not open.
pub(super) fn open_store(
    root: &Path,
    mapping: DsrMapping,
    mismatch: DsrMappingMismatch,
) -> crate::v2::Result<DsrStore> {
    let config = StoreConfig {
        mapping,
        mapping_mismatch: mismatch,
        ..StoreConfig::default()
    };
    DsrStore::open(root, config).map(|(store, _)| store)
}

impl Engine {
    pub fn open(root: &Path, mapping: DsrMapping) -> Self {
        Self::open_with(root, mapping, DsrMappingMismatch::Refuse)
    }

    pub fn open_with(root: &Path, mapping: DsrMapping, mismatch: DsrMappingMismatch) -> Self {
        let store = Arc::new(open_store(root, mapping, mismatch).unwrap());
        let dispatch = Arc::new(Dispatcher::new(Arc::clone(&store)));
        Self { store, dispatch }
    }

    /// Two caller pools: "wide" expects one more dimension than "a".
    pub async fn fixture(root: &Path, mapping: DsrMapping) -> Self {
        let engine = Self::open(root, mapping);
        let space = json!({"id": "map-space", "dimensions": DIMENSIONS, "mode": "caller"});
        let created = engine
            .send(request(
                "pool.put",
                Some("a"),
                json!({"capacity": 500, "vector_space": space}),
            ))
            .await;
        assert_eq!(created.status, Status::Committed, "{:?}", created.error);
        let space = json!({"id": "wide", "dimensions": DIMENSIONS + 1, "mode": "caller"});
        let payload = json!({"capacity": 4, "vector_space": space});
        let put = request("pool.put", Some("wide"), payload);
        let wide = engine.send(put).await;
        assert_eq!(wide.status, Status::Committed, "{:?}", wide.error);
        engine
    }
}

impl Engine {
    /// A checkpoint of everything admitted so far; writes resume after it.
    pub async fn checkpoint_now(&self) {
        self.store.flush(Duration::from_secs(10)).await.unwrap();
        self.store.pause_writes().unwrap();
        let manifest = self.store.checkpoint().unwrap();
        assert!(manifest.body.snapshot.is_some());
        self.store.resume_writes().unwrap();
    }

    pub async fn send(&self, request: Request) -> Response {
        self.dispatch.handle(request, Instant::now()).await
    }

    pub fn stop(self) {
        drop(self.dispatch);
        Arc::try_unwrap(self.store)
            .ok()
            .unwrap()
            .shutdown(Duration::from_secs(10))
            .unwrap();
    }
}

/// `count` seeded unit vectors.
pub(super) fn vectors(count: usize, seed: u64) -> Vec<Vec<f32>> {
    let mut stream = Stream::new(seed, 41);
    let unit = |stream: &mut Stream| {
        let mut values: Vec<f32> = (0..DIMENSIONS).map(|_| stream.symmetric()).collect();
        let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
        values.iter_mut().for_each(|v| *v /= length);
        values
    };
    (0..count).map(|_| unit(&mut stream)).collect()
}

/// A learn payload of the given events, in order.
pub(super) fn learn_of(events: &[Value]) -> Value {
    json!({ "events": events })
}

/// Learns of the stream after which a grown pool has published units, so
/// a learn writes rows beyond its header: a unit is published only once
/// enough inputs each shaped it (`mapping::provisional`).
pub(super) const UNITS_AFTER: usize = 8;

/// A concept's direction plus a little seeded noise, at unit length.
fn member(concept: &[f32], noise: &[f32]) -> Vec<f32> {
    let mut values: Vec<f32> = concept
        .iter()
        .zip(noise)
        .map(|(c, n)| c + 0.3 * n)
        .collect();
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter_mut().for_each(|v| *v /= length);
    values
}

/// Event `index` of a seeded stream over four concepts (every item a fresh
/// member of one, so units rest on many inputs and are published): input,
/// up to two context items, up to two used patterns.
pub(super) fn event(index: usize) -> Value {
    let concepts = vectors(4, 999);
    let noise = vectors(5, 1000 + index as u64);
    let item = |k: usize| member(&concepts[(index + k) % concepts.len()], &noise[k]);
    let all: Vec<Vec<f32>> = (0..5).map(item).collect();
    json!({
        "input": all[0],
        "context": all[1..1 + index % 3],
        "used": all[3..3 + index % 2 + 1],
    })
}

pub(super) fn learn_request(index: usize) -> Request {
    request(
        "internal.mapping.learn",
        Some("a"),
        learn_of(&[event(index)]),
    )
}

impl Engine {
    pub async fn learn(&self, events: std::ops::Range<usize>) {
        for index in events {
            let response = self.send(learn_request(index)).await;
            assert_eq!(response.status, Status::Committed, "{:?}", response.error);
        }
    }

    pub async fn activate(&self, pool: &str, input: &[f32], context: &[Vec<f32>]) -> Response {
        let payload = json!({"input": input, "context": context});
        let request = request("internal.mapping.activate", Some(pool), payload);
        self.send(request).await
    }

    pub async fn stats(&self) -> Value {
        let response = self.send(request("stats.get", None, json!({}))).await;
        assert_eq!(response.status, Status::Ok);
        response.result.unwrap()
    }

    /// The digest of the pool's whole saved mapping, activations for fixed
    /// probes and the mapping's stats: identical mappings give identical
    /// fingerprints.
    pub async fn fingerprint(&self) -> Value {
        let probes = vectors(6, 77);
        let mut readouts = Vec::new();
        for (index, probe) in probes.iter().enumerate() {
            let context = &probes[..index % 3];
            let response = self.activate("a", probe, context).await;
            assert_eq!(response.status, Status::Ok, "{:?}", response.error);
            readouts.push(response.result.unwrap());
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        let digest = self.store.mapping_digest_until("a", deadline).unwrap();
        json!({"digest": digest, "activations": readouts, "mapping": self.stats().await["mapping"]})
    }
}
