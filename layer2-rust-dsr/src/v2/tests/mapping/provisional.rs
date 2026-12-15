//! What the store writes holds nothing provisional: after 1 to
//! `PUBLISH_AFTER - 1` learns of one embedding each, no journal or
//! checkpoint file holds an input or its centred form (as f32 bytes, in a
//! base64 journal string, or as decimal text); once enough distinct inputs
//! have arrived the mapping is written and reopens exactly, from the journal
//! tail and from a checkpoint.
use super::{request, vectors, Engine, VARIANTS};
use crate::v2::mapping::provisional::PUBLISH_AFTER;
use crate::v2::tests::directory;
use crate::v2::tests::traces::{binary_copy, decoded, forms, text_copy};
use mfn_binary_protocol::v2::Status;
use serde_json::json;
use std::path::Path;

/// Every byte of every file under `root`, and the base64 strings in them
/// decoded.
fn written(root: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let file = std::fs::read(&path).unwrap();
                bytes.extend(decoded(&file));
                bytes.extend(file);
            }
        }
    }
    bytes
}

impl Engine {
    async fn learn_one(&self, input: &[f32]) {
        let payload = super::learn_of(&[json!({"input": input})]);
        let learn = request("internal.mapping.learn", Some("a"), payload);
        let response = self.send(learn).await;
        assert_eq!(response.status, Status::Committed, "{:?}", response.error);
    }
}

fn assert_no_trace(root: &Path, inputs: &[Vec<f32>], what: &str) {
    let bytes = written(root);
    let targets = forms(inputs);
    assert_eq!(binary_copy(&bytes, &targets), None, "{what}");
    assert!(!text_copy(&bytes, &targets), "{what}: as text");
}

#[tokio::test]
async fn fewer_than_enough_learns_write_no_input_to_any_file() {
    let inputs = vectors(PUBLISH_AFTER - 1, 51);
    for mapping in VARIANTS {
        for count in 1..PUBLISH_AFTER {
            let root = directory();
            let engine = Engine::fixture(root.path(), mapping).await;
            for input in &inputs[..count] {
                engine.learn_one(input).await;
            }
            engine
                .store
                .flush(std::time::Duration::from_secs(10))
                .await
                .unwrap();
            let what = format!("{mapping:?} after {count} learns");
            assert_no_trace(root.path(), &inputs[..count], &format!("{what}, journal"));
            engine.checkpoint_now().await;
            engine.stop();
            assert_no_trace(
                root.path(),
                &inputs[..count],
                &format!("{what}, checkpoint"),
            );
        }
    }
}

/// Members of three far-apart concepts, round robin.
fn members(count: usize) -> Vec<Vec<f32>> {
    let centres = vectors(3, 52);
    let noise = vectors(count, 53);
    let member = |index: usize| {
        let raw = centres[index % 3].iter().zip(&noise[index]);
        let raw: Vec<f32> = raw.map(|(c, n)| c + 0.25 * n).collect();
        let length = raw.iter().map(|v| v * v).sum::<f32>().sqrt();
        raw.iter().map(|v| v / length).collect::<Vec<f32>>()
    };
    (0..count).map(member).collect()
}

#[tokio::test]
async fn enough_distinct_learns_are_written_and_reopen_exactly() {
    for mapping in VARIANTS {
        let root = directory();
        let engine = Engine::fixture(root.path(), mapping).await;
        let learned = members(24);
        for pair in learned.windows(2) {
            let payload = super::learn_of(&[json!({"input": pair[1], "used": [pair[0]]})]);
            let learn = request("internal.mapping.learn", Some("a"), payload);
            assert_eq!(engine.send(learn).await.status, Status::Committed);
        }
        let probes = members(3);
        let mut reads = Vec::new();
        for probe in &probes {
            let read = engine.activate("a", probe, &[]).await.result.unwrap();
            assert_eq!(read["learned"], true);
            assert!(read["units"].as_u64().unwrap() > 0);
            reads.push(read);
        }
        let live = (engine.fingerprint().await, reads);
        engine.stop();
        for checkpoint in [false, true] {
            let reopened = Engine::open(root.path(), mapping);
            let mut again = Vec::new();
            for probe in &probes {
                again.push(reopened.activate("a", probe, &[]).await.result.unwrap());
            }
            assert_eq!((reopened.fingerprint().await, again), live, "{mapping:?}");
            if checkpoint {
                reopened.checkpoint_now().await;
            }
            reopened.stop();
        }
    }
}

#[tokio::test]
async fn warm_restores_provisional_waiting_without_wal_writes_or_raw_traces() {
    let root = directory();
    let engine = Engine::fixture(root.path(), mfn_core::v2::DsrMapping::Grown).await;
    let samples = members(12);
    for input in &samples[..9] {
        engine.learn_one(input).await;
    }
    assert_eq!(engine.stats().await["mapping"]["units"], 0);
    engine.stop();
    let reopened = Engine::open(root.path(), mfn_core::v2::DsrMapping::Grown);
    let before = reopened
        .store
        .flush(std::time::Duration::from_secs(5))
        .await
        .unwrap();
    let warm = request(
        "internal.mapping.warm",
        Some("a"),
        json!({"embeddings": &samples[..9]}),
    );
    let warmed = reopened.send(warm).await;
    assert_eq!(warmed.status, Status::Ok, "{:?}", warmed.error);
    let result = warmed.result.unwrap();
    assert_eq!(result["warmed"], 9);
    assert_eq!(result["units"], 0);
    assert_eq!(result["events"], 9);
    let after = reopened
        .store
        .flush(std::time::Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(after.sequence, before.sequence, "warm writes zero WAL");
    assert_no_trace(root.path(), &samples[..9], "warm persists no raw traces");
    for input in &samples[9..12] {
        reopened.learn_one(input).await;
    }
    assert!(reopened.stats().await["mapping"]["units"].as_u64().unwrap() > 0);
    let live = reopened.fingerprint().await;
    reopened.stop();
    let final_open = Engine::open(root.path(), mfn_core::v2::DsrMapping::Grown);
    assert_eq!(final_open.fingerprint().await, live);
    final_open.stop();
}
