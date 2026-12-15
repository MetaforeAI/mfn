//! The same events give the same mapping live, after reopening from a
//! checkpoint plus the journal tail, from the journal tail only, and with
//! every learn sent twice under one operation ID.
use super::{event, learn_of, learn_request, vectors, Engine, DIMENSIONS, VARIANTS};
use crate::v2::tests::directory;
use mfn_binary_protocol::v2::Status;
use mfn_core::v2::DsrMapping;
use std::time::Duration;

const EVENTS: usize = 9;

async fn checkpointed(mapping: DsrMapping) -> serde_json::Value {
    let root = directory();
    let engine = Engine::fixture(root.path(), mapping).await;
    engine.learn(0..5).await;
    engine.store.flush(Duration::from_secs(10)).await.unwrap();
    engine.store.pause_writes().unwrap();
    let manifest = engine.store.checkpoint().unwrap();
    assert!(manifest.body.snapshot.is_some());
    engine.store.resume_writes().unwrap();
    engine.learn(5..EVENTS).await;
    let live = engine.fingerprint().await;
    engine.stop();
    for _ in 0..2 {
        let reopened = Engine::open(root.path(), mapping);
        assert_eq!(reopened.fingerprint().await, live, "checkpoint + tail");
        reopened.stop();
    }
    live
}

async fn tail_only(mapping: DsrMapping) -> serde_json::Value {
    let root = directory();
    let engine = Engine::fixture(root.path(), mapping).await;
    engine.learn(0..EVENTS).await;
    let live = engine.fingerprint().await;
    engine.stop();
    let reopened = Engine::open(root.path(), mapping);
    assert_eq!(reopened.fingerprint().await, live, "journal tail only");
    reopened.stop();
    live
}

/// Every learn twice under its operation ID, and once more after a reopen:
/// applied once, the same receipt each time.
async fn retried(mapping: DsrMapping) -> serde_json::Value {
    let root = directory();
    let engine = Engine::fixture(root.path(), mapping).await;
    let mut requests = Vec::new();
    for index in 0..EVENTS {
        let request = learn_request(index);
        let first = engine.send(request.clone()).await;
        let again = engine.send(request.clone()).await;
        assert_eq!(first.status, Status::Committed, "{:?}", first.error);
        assert_eq!(again.status, Status::Committed);
        assert_eq!(first.receipts, again.receipts, "applied once");
        requests.push((request, first.receipts));
    }
    let live = engine.fingerprint().await;
    engine.stop();
    let reopened = Engine::open(root.path(), mapping);
    for (request, receipts) in requests {
        let response = reopened.send(request).await;
        assert_eq!(response.receipts, receipts, "retried after reopen");
    }
    assert_eq!(reopened.fingerprint().await, live);
    reopened.stop();
    live
}

#[tokio::test]
async fn the_mapping_is_identical_live_after_checkpoint_after_tail_and_after_retries() {
    for mapping in VARIANTS {
        let reference = checkpointed(mapping).await;
        let activations = reference["activations"].as_array().unwrap();
        assert!(activations.iter().all(|a| a["learned"] == true));
        assert_eq!(reference["mapping"]["events"], EVENTS);
        assert_eq!(tail_only(mapping).await, reference, "{mapping:?}");
        assert_eq!(retried(mapping).await, reference, "{mapping:?}");
    }
}

#[tokio::test]
async fn an_operation_id_reused_for_another_learn_conflicts() {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    let first = learn_request(0);
    assert_eq!(engine.send(first.clone()).await.status, Status::Committed);
    let mut other = learn_request(1);
    other.operation_id = first.operation_id;
    let response = engine.send(other).await;
    let error = response.error.unwrap();
    assert_eq!((error.code.as_str(), error.retryable), ("conflict", false));
    assert_eq!(engine.stats().await["mapping"]["events"], 1);
    engine.stop();
}

/// `internal.mapping.activate` also answers the relation readout: null
/// before anything is learned, and after learns, for a learned input, a
/// unit-length pattern of the pool's dimension beside the readout.
#[tokio::test]
async fn activate_answers_the_relation_readout_beside_the_readout() {
    for mapping in VARIANTS {
        let root = directory();
        let engine = Engine::fixture(root.path(), mapping).await;
        let probe = vectors(1, 9).remove(0);
        let fresh = engine.activate("a", &probe, &[]).await.result.unwrap();
        assert!(fresh["related"].is_null(), "{mapping:?}: {fresh}");
        assert_eq!(fresh["mode"], "unlearned", "{mapping:?}: {fresh}");
        assert_eq!(fresh["support"], 0, "{mapping:?}: {fresh}");
        assert_eq!(fresh["strength"], 0.0, "{mapping:?}: {fresh}");
        engine.learn(0..30).await;
        let taught: Vec<f32> = serde_json::from_value(event(0)["input"].clone()).unwrap();
        let read = engine.activate("a", &taught, &[]).await.result.unwrap();
        let related: Vec<f32> = serde_json::from_value(read["related"].clone()).unwrap();
        assert_eq!(related.len(), DIMENSIONS);
        let length = related.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((length - 1.0).abs() < 1e-5, "{mapping:?}: unit length");
        assert_answered(&read, mapping, 1);
        let readout: Vec<f32> = serde_json::from_value(read["readout"].clone()).unwrap();
        assert_eq!(readout.len(), DIMENSIONS);
        engine.stop();
    }
}

fn axis_member(axis: usize, noise: &[f32]) -> Vec<f32> {
    let mut values: Vec<f32> = noise
        .iter()
        .enumerate()
        .map(|(d, &n)| f32::from(u8::from(d == axis)) + 0.25 * n)
        .collect();
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter_mut().for_each(|v| *v /= length);
    values
}

async fn send_learn(engine: &Engine, input: &[f32], used: &[&[f32]]) {
    let payload = learn_of(&[serde_json::json!({"input": input, "used": used})]);
    let req = super::request("internal.mapping.learn", Some("a"), payload);
    let resp = engine.send(req).await;
    assert_eq!(resp.status, Status::Committed, "{:?}", resp.error);
}

fn assert_answered(read: &serde_json::Value, mapping: DsrMapping, min_support: u64) {
    assert!(read["related"].is_array(), "{mapping:?}: {read}");
    let mode = read["mode"].as_str().unwrap();
    assert!(
        matches!(mode, "covered" | "near" | "contextual"),
        "{mapping:?}: {mode}"
    );
    assert!(
        read["support"].as_u64().unwrap() >= min_support,
        "{mapping:?}: {read}"
    );
    let strength = read["strength"].as_f64().unwrap();
    assert!(
        strength.is_finite() && strength > 0.0,
        "{mapping:?}: {strength}"
    );
}

fn assert_silent(read: &serde_json::Value, learned: bool, mode: &str) {
    assert_eq!(read["learned"], learned);
    assert!(read["related"].is_null());
    assert_eq!(read["mode"], mode);
    assert_eq!(
        (read["support"].as_u64(), read["strength"].as_f64()),
        (Some(0), Some(0.0))
    );
}

async fn check_variant_modes(mapping: DsrMapping, noise: &[Vec<f32>], stranger: &[f32]) {
    let root = directory();
    let engine = Engine::fixture(root.path(), mapping).await;
    let fresh = engine
        .activate("a", &axis_member(0, &noise[0]), &[])
        .await
        .result
        .unwrap();
    assert_silent(&fresh, false, "unlearned");
    for step in 0..18 {
        let sample = axis_member(step % 3, &noise[1 + step]);
        send_learn(&engine, &sample, &[]).await;
    }
    for cue in [axis_member(0, &noise[19]), stranger.to_vec()] {
        let silent = engine.activate("a", &cue, &[]).await.result.unwrap();
        assert_silent(&silent, true, "abstained");
    }
    let k = 6u64;
    for step in 0..k as usize {
        let a = axis_member(0, &noise[20 + step]);
        let b = axis_member(1, &noise[28 + step]);
        send_learn(&engine, &a, &[b.as_slice()]).await;
    }
    if mapping != DsrMapping::Sparse {
        let silent = engine.activate("a", stranger, &[]).await.result.unwrap();
        assert_silent(&silent, true, "abstained");
    }
    let probe = axis_member(0, &noise[39]);
    let read = engine.activate("a", &probe, &[]).await.result.unwrap();
    assert_answered(&read, mapping, k);
    engine.stop();
    let reopened = Engine::open(root.path(), mapping);
    assert_eq!(
        reopened.activate("a", &probe, &[]).await.result.unwrap(),
        read,
        "{mapping:?}: mode/support/strength survive reopen"
    );
    reopened.stop();
}

#[tokio::test]
async fn activate_reports_unlearned_abstained_and_supported_modes() {
    let noise = vectors(40, 811);
    let mut stranger = vec![0.0f32; DIMENSIONS];
    stranger[10] = 1.0;
    for mapping in [
        DsrMapping::Grown,
        DsrMapping::Sparse,
        DsrMapping::Linear,
        DsrMapping::Mlp,
    ] {
        check_variant_modes(mapping, &noise, &stranger).await;
    }
}

/// One learn of several events applies them in order in one journal
/// admission: the mapping is the one the same events give one learn at a
/// time, and it reopens identical.
#[tokio::test]
async fn one_learn_of_several_events_equals_those_events_learned_one_by_one() {
    for mapping in VARIANTS {
        let one_by_one = directory();
        let engine = Engine::fixture(one_by_one.path(), mapping).await;
        engine.learn(0..4).await;
        let expected = engine.fingerprint().await;
        engine.stop();
        let root = directory();
        let engine = Engine::fixture(root.path(), mapping).await;
        let events: Vec<_> = (0..4).map(event).collect();
        let request = super::request("internal.mapping.learn", Some("a"), learn_of(&events));
        let response = engine.send(request).await;
        assert_eq!(response.status, Status::Committed, "{:?}", response.error);
        assert_eq!(engine.fingerprint().await, expected, "{mapping:?}");
        engine.stop();
        let learns = super::crash::payloads(root.path())
            .into_iter()
            .filter(|payload| payload["kind"] == "mapping_learn")
            .count();
        assert_eq!(learns, 1, "one journal admission");
        let reopened = Engine::open(root.path(), mapping);
        assert_eq!(reopened.fingerprint().await, expected, "reopened");
        reopened.stop();
    }
}
