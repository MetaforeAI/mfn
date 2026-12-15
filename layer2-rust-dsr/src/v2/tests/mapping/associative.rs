//! Opt-in heads must not change Grown's published vocabulary. Their learned
//! readout, bytes, and operation receipts must survive both recovery paths.
use super::{event, held::refusal, learn_request, request, Engine};
use crate::v2::{learned::Learned, tests::directory};
use mfn_binary_protocol::v2::Status;
use mfn_core::v2::DsrMapping;
use serde_json::{json, Value};

async fn vocabulary(engine: &Engine) -> Value {
    let mut readouts = Vec::new();
    let mut units = 0u64;
    for i in 0..4 {
        let probe: Vec<f32> = serde_json::from_value(event(i)["input"].clone()).unwrap();
        let read = engine.activate("a", &probe, &[]).await.result.unwrap();
        units = read["units"].as_u64().unwrap();
        readouts.push(read["readout"].clone());
    }
    assert!(units > 0, "published unit");
    json!({"units": units, "readouts": readouts})
}

async fn surface(engine: &Engine, mean: &[f32]) -> Value {
    let cue: Vec<f32> = serde_json::from_value(event(1)["input"].clone()).unwrap();
    let read = engine.activate("a", &cue, &[]).await.result.unwrap();
    let dir: Vec<f32> = serde_json::from_value(read["related"].clone()).expect("a positive probe");
    let mode = read["mode"].as_str().expect("mode");
    assert!(matches!(mode, "covered" | "contextual"), "{mode}");
    assert!(read["support"].as_u64().unwrap() >= 1);
    let strength = read["strength"].as_f64().unwrap();
    assert!(strength.is_finite() && strength > 0.0);
    let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!(norm(mean) > 1e-4 && (norm(&dir) - 1.0).abs() < 2e-5);
    let parallel: f32 = dir.iter().zip(mean).map(|(d, m)| d * m).sum();
    assert!(
        parallel.abs() / norm(mean) < 2e-5,
        "native relation is not perpendicular to the persisted centre"
    );
    json!({"fingerprint": engine.fingerprint().await, "read": read, "units": vocabulary(engine).await})
}

fn centre(engine: &Engine) -> Vec<f32> {
    let guard = engine.store.state.read();
    let installed = guard.pools["a"].mapping.as_ref().unwrap();
    let Learned::Grown(grown) = installed.learned.as_ref() else {
        panic!("default changed")
    };
    grown.published_mean().to_vec()
}

async fn grown_vocabulary() -> (Value, Vec<f32>) {
    let root = directory();
    let engine = Engine::fixture(root.path(), DsrMapping::Grown).await;
    engine.learn(0..24).await;
    let result = (vocabulary(&engine).await, centre(&engine));
    engine.stop();
    result
}

async fn reset_twice(root: &std::path::Path, mode: DsrMapping, cue: &[f32]) {
    let reopened = Engine::open(root, mode);
    let reset = request("internal.mapping.reset", Some("a"), json!({}));
    let receipt = reopened.send(reset.clone()).await;
    assert_eq!(receipt.status, Status::Committed);
    reopened.stop();
    let clean = Engine::open(root, mode);
    assert_eq!(clean.send(reset).await.receipts, receipt.receipts);
    assert_eq!(clean.stats().await["mapping"]["bytes"], 0);
    assert!(clean.activate("a", cue, &[]).await.result.unwrap()["related"].is_null());
    clean.stop();
}

#[tokio::test]
async fn experimental_arms_preserve_units_and_replay_their_own_rows_only() {
    let (units, mean) = grown_vocabulary().await;
    let mut charges = Vec::new();
    for (mode, wrong) in [
        (DsrMapping::Linear, DsrMapping::Mlp),
        (DsrMapping::Mlp, DsrMapping::Linear),
    ] {
        let root = directory();
        let engine = Engine::fixture(root.path(), mode).await;
        let cue = super::vectors(1, 1).remove(0);
        let fresh = engine.activate("a", &cue, &[]).await.result.unwrap();
        assert!(fresh["related"].is_null());
        assert_eq!(fresh["mode"], "unlearned");
        assert_eq!(fresh["support"], 0);
        assert_eq!(fresh["strength"], 0.0);
        engine.learn(0..23).await;
        let last = learn_request(23);
        let first = engine.send(last.clone()).await;
        assert_eq!(first.status, Status::Committed, "{:?}", first.error);
        let live = surface(&engine, &mean).await;
        assert_eq!(live["units"], units);
        let stats = &live["fingerprint"]["mapping"];
        let name = format!("{mode:?}").to_lowercase();
        assert_eq!(stats["variant"], name);
        charges.push(stats["bytes"].as_u64().unwrap());
        engine.stop();
        for snap in [false, true] {
            let mismatch = refusal(root.path(), wrong);
            assert!(
                mismatch.contains(&format!("written by the {name} variant")),
                "{mismatch}"
            );
            let reopened = Engine::open(root.path(), mode);
            assert_eq!(reopened.send(last.clone()).await.receipts, first.receipts);
            assert_eq!(surface(&reopened, &mean).await, live, "snapshot={snap}");
            if !snap {
                reopened.checkpoint_now().await;
            }
            reopened.stop();
        }
        reset_twice(root.path(), mode, &cue).await;
    }
    assert!(charges[0] > 0);
    assert_eq!(charges[0], charges[1]);
}

/// Changing one novel target must not leave target-dependent weights, even if
/// both arms merely suppress their predictions until there is more evidence.
#[tokio::test]
async fn an_unpublished_pair_does_not_train_or_serve_a_head() {
    let cues = super::vectors(3, 447);
    for mode in [DsrMapping::Linear, DsrMapping::Mlp] {
        let mut states = Vec::new();
        for target in &cues[1..] {
            let root = directory();
            let engine = Engine::fixture(root.path(), mode).await;
            let payload = super::learn_of(&[json!({"input": cues[0], "used": [target]})]);
            let req = request("internal.mapping.learn", Some("a"), payload);
            let received = engine.send(req.clone()).await;
            assert_eq!(received.status, Status::Committed);
            engine.stop();
            let reopened = Engine::open(root.path(), mode);
            assert_eq!(reopened.send(req).await.receipts, received.receipts);
            let read = reopened.activate("a", &cues[0], &[]).await.result.unwrap();
            assert!(read["related"].is_null());
            assert_eq!(read["mode"], "abstained");
            assert_eq!(read["support"], 0);
            assert_eq!(read["strength"], 0.0);
            states.push(reopened.fingerprint().await);
            reopened.stop();
        }
        assert_eq!(
            states[0], states[1],
            "{mode:?}: learned from unpublished targets"
        );
    }
}
