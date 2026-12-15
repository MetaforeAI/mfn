//! What layer 2's durable mapping costs, per variant, through the layer's
//! own dispatch (no socket): microseconds per `internal.mapping.learn`
//! (accepted durability: learn, delta, journal admission; and committed:
//! plus the journal sync) and per `internal.mapping.activate`, bytes
//! journalled per learn (the first learn writes every row), and the
//! checkpoint's bytes for the mapping.
//!
//! Usage: `mapping_store_bench <empty private directory> [dimensions (768)]
//! [learns (200)]`. Seeded random unit vectors stand in for embeddings;
//! context 0..2 items, used 1..2 patterns. Prints one JSON object.
use mfn_binary_protocol::v2::{Request, Status};
use mfn_core::v2::{DsrMapping, Durability, OperationId};
use mfn_layer2_dsr::v2::mapping::{
    associative::{Associative, Mode},
    grown::{Grown, GrownConfig},
    sparse::{Sparse, SparseConfig},
    Event, RowShape, Stream,
};
use mfn_layer2_dsr::v2::{Dispatcher, DsrStore};
use mfn_layer2_dsr::StoreConfig;
use mfn_persistence::{Event as JournalEvent, Journal, JournalConfig};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

struct Turn {
    input: Vec<f32>,
    context: Vec<Vec<f32>>,
    used: Vec<Vec<f32>>,
}

fn unit(stream: &mut Stream, dimensions: usize) -> Vec<f32> {
    let mut values: Vec<f32> = (0..dimensions).map(|_| stream.symmetric()).collect();
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter_mut().for_each(|v| *v /= length);
    values
}

fn turns(count: usize, dimensions: usize) -> Vec<Turn> {
    let mut stream = Stream::new(5, 0x6d61_7062);
    let mut draw =
        |n: usize| -> Vec<Vec<f32>> { (0..n).map(|_| unit(&mut stream, dimensions)).collect() };
    (0..count)
        .map(|index| Turn {
            input: draw(1).remove(0),
            context: draw(index % 3),
            used: draw(1 + index % 2),
        })
        .collect()
}

fn request(operation: &str, payload: Value, durability: Option<Durability>) -> Request {
    Request {
        version: 2,
        request_id: "bench".into(),
        operation: operation.into(),
        pool_id: Some("a".into()),
        payload,
        timeout_ms: Some(30_000),
        operation_id: durability.map(|_| OperationId::new()),
        durability,
    }
}

async fn send(dispatch: &Arc<Dispatcher>, request: Request, expected: Status) -> Duration {
    let started = Instant::now();
    let response = dispatch.handle(request, Instant::now()).await;
    let elapsed = started.elapsed();
    assert_eq!(response.status, expected, "{:?}", response.error);
    elapsed
}

fn summary(mut samples: Vec<Duration>) -> Value {
    samples.sort();
    let micros = |d: Duration| d.as_secs_f64() * 1e6;
    let mean = samples.iter().map(|d| micros(*d)).sum::<f64>() / samples.len() as f64;
    json!({"count": samples.len(), "mean_us": mean.round(),
        "p50_us": micros(samples[samples.len() / 2]).round(),
        "p95_us": micros(samples[samples.len() * 95 / 100]).round(),
        "max_us": micros(samples[samples.len() - 1]).round()})
}

fn learn_payload(turn: &Turn) -> Value {
    json!({"events": [{"input": turn.input, "context": turn.context, "used": turn.used}]})
}

/// Sizes in bytes of the journalled learn effects, in order.
fn journalled(directory: &Path) -> Vec<usize> {
    let config = JournalConfig {
        owner: "layer2".into(),
        ..Default::default()
    };
    let mut sizes = Vec::new();
    let (mut journal, _) = Journal::open(directory, config, |event: &JournalEvent| {
        if event.payload["kind"] == "mapping_learn" {
            sizes.push(serde_json::to_vec(&event.payload).expect("json").len());
        }
        Ok(())
    })
    .expect("journal");
    journal.shutdown(Duration::from_secs(10)).expect("shutdown");
    sizes
}

fn directory_bytes(directory: &Path) -> u64 {
    let entries = std::fs::read_dir(directory).expect("directory");
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => directory_bytes(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

/// The same events on a standalone mapping: its row count and row bytes
/// for the standalone seed (the store separately reports its actual bytes).
fn rows(choice: DsrMapping, dimensions: usize, all: &[Turn]) -> Value {
    fn teach<M: RowShape>(mut mapping: M, all: &[Turn]) -> Value {
        for turn in all {
            let context: Vec<&[f32]> = turn.context.iter().map(Vec::as_slice).collect();
            let used: Vec<&[f32]> = turn.used.iter().map(Vec::as_slice).collect();
            let event = Event {
                input: &turn.input,
                context: &context,
                used: &used,
            };
            mapping.learn(&event);
        }
        json!({"rows": mapping.row_count(), "row_bytes": mapping.row_bytes(),
               "saved_bytes": mapping.save().len()})
    }
    match choice {
        DsrMapping::Grown => teach(
            Grown::new(GrownConfig::for_dimensions(dimensions), 1).expect("config"),
            all,
        ),
        DsrMapping::Linear => teach(
            Associative::new(Mode::Linear, dimensions, 1).expect("config"),
            all,
        ),
        DsrMapping::Mlp => teach(
            Associative::new(Mode::Mlp, dimensions, 1).expect("config"),
            all,
        ),
        DsrMapping::Sparse => teach(
            Sparse::new(SparseConfig::for_dimensions(dimensions), 1).expect("config"),
            all,
        ),
    }
}

async fn learn_all(
    dispatch: &Arc<Dispatcher>,
    all: &[Turn],
    durability: Durability,
) -> Vec<Duration> {
    let expected = if durability == Durability::Committed {
        Status::Committed
    } else {
        Status::Accepted
    };
    let mut samples = Vec::new();
    for turn in all {
        let request = request(
            "internal.mapping.learn",
            learn_payload(turn),
            Some(durability),
        );
        samples.push(send(dispatch, request, expected).await);
    }
    samples
}

async fn activate_all(dispatch: &Arc<Dispatcher>, all: &[Turn]) -> Vec<Duration> {
    let mut samples = Vec::new();
    for turn in all {
        let payload = json!({"input": turn.input, "context": turn.context});
        samples.push(
            send(
                dispatch,
                request("internal.mapping.activate", payload, None),
                Status::Ok,
            )
            .await,
        );
    }
    samples
}

fn open(directory: &Path, mapping: DsrMapping) -> (Arc<DsrStore>, Arc<Dispatcher>) {
    use std::os::unix::fs::DirBuilderExt;
    let mut builder = std::fs::DirBuilder::new();
    builder
        .recursive(true)
        .mode(0o700)
        .create(directory)
        .expect("directory");
    let config = StoreConfig {
        mapping,
        ..StoreConfig::default()
    };
    let store = Arc::new(DsrStore::open(directory, config).expect("open").0);
    let dispatch = Arc::new(Dispatcher::new(Arc::clone(&store)));
    (store, dispatch)
}

fn stop(store: Arc<DsrStore>, dispatch: Arc<Dispatcher>) {
    drop(dispatch);
    let mut store = Arc::try_unwrap(store).ok().expect("sole owner");
    store.shutdown(Duration::from_secs(30)).expect("shutdown");
}

async fn variant(root: &Path, choice: DsrMapping, dimensions: usize, learns: usize) -> Value {
    let directory = root.join(format!("{choice:?}").to_lowercase());
    let all = turns(learns, dimensions);
    let (store, dispatch) = open(&directory, choice);
    let space = json!({"id": "bench", "dimensions": dimensions, "mode": "caller"});
    let pool = request(
        "pool.put",
        json!({"capacity": 10, "vector_space": space}),
        Some(Durability::Committed),
    );
    send(&dispatch, pool, Status::Committed).await;
    let accepted = learn_all(&dispatch, &all, Durability::Accepted).await;
    let committed = learn_all(&dispatch, &all[..learns / 10], Durability::Committed).await;
    let activated = activate_all(&dispatch, &all).await;
    let stats = store
        .mapping_stats_until(Instant::now() + Duration::from_secs(5))
        .expect("stats");
    stop(store, dispatch);
    let sizes = journalled(&directory);
    let rest = &sizes[1..];
    let before = directory_bytes(&directory);
    let (store, dispatch) = open(&directory, choice);
    store.pause_writes().expect("pause");
    let started = Instant::now();
    store.checkpoint().expect("checkpoint");
    let checkpoint_ms = started.elapsed().as_millis();
    store.resume_writes().expect("resume");
    stop(store, dispatch);
    let reopened = Instant::now();
    let (store, dispatch) = open(&directory, choice);
    let reopen_ms = reopened.elapsed().as_millis();
    stop(store, dispatch);
    let mut every = all;
    every.extend(turns(learns, dimensions).into_iter().take(learns / 10));
    json!({
        "variant": format!("{choice:?}").to_lowercase(), "dimensions": dimensions,
        "learn_accepted": summary(accepted), "learn_committed": summary(committed),
        "activate": summary(activated), "stats": stats,
        "journal_first_learn_bytes": sizes[0],
        "journal_learn_bytes_mean": rest.iter().sum::<usize>() / rest.len(),
        "journal_learn_bytes_max": rest.iter().max(),
        "journal_learn_bytes_min": rest.iter().min(),
        "directory_bytes_before_checkpoint": before,
        "directory_bytes_after_checkpoint": directory_bytes(&directory),
        "checkpoint_ms": checkpoint_ms, "reopen_from_checkpoint_ms": reopen_ms,
        "standalone": rows(choice, dimensions, &every),
    })
}

#[tokio::main]
async fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let Some(root) = arguments.get(1).map(PathBuf::from) else {
        eprintln!("usage: mapping_store_bench <empty private directory> [dimensions] [learns]");
        std::process::exit(2);
    };
    let dimensions = arguments
        .get(2)
        .map_or(768, |text| text.parse().expect("dimensions"));
    let learns: usize = arguments
        .get(3)
        .map_or(200, |text| text.parse().expect("learns"));
    assert!(learns >= 20, "at least 20 learns");
    let mut results = Vec::new();
    for choice in [
        DsrMapping::Grown,
        DsrMapping::Sparse,
        DsrMapping::Linear,
        DsrMapping::Mlp,
    ] {
        results.push(variant(&root, choice, dimensions, learns).await);
    }
    println!("{}", serde_json::to_string_pretty(&results).expect("json"));
}
