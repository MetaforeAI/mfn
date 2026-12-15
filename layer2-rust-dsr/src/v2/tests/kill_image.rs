//! A kill image (the files as SIGKILL leaves them after a flush) taken
//! after every few engine-shaped learns reopens to the live published state.
use super::directory;
use super::mapping::{request, vectors, Engine, DIMENSIONS, VARIANTS};
use mfn_binary_protocol::v2::Status;
use serde_json::{json, Value};

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir(to).unwrap();
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o700)).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// `count` memories in a few clusters, so units are born, won and merged.
fn memories(count: usize) -> Vec<Vec<f32>> {
    let centres = vectors(5, 4242);
    let noise = vectors(count, 777);
    (0..count)
        .map(|i| {
            let centre = &centres[i * 7 % 5];
            let mut v: Vec<f32> = centre
                .iter()
                .zip(&noise[i])
                .map(|(c, n)| c + 0.35 * n)
                .collect();
            let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.iter_mut().for_each(|x| *x /= length);
            assert_eq!(v.len(), DIMENSIONS);
            v
        })
        .collect()
}

/// The engine's learn for memory k: input its embedding, up to three used.
fn engine_event(all: &[Vec<f32>], k: usize) -> Value {
    let from = k.saturating_sub(3);
    json!({"input": all[k], "used": all[from..k]})
}

#[tokio::test]
async fn a_kill_image_after_every_few_engine_shaped_learns_gives_the_live_published_state() {
    let all = memories(70);
    for mapping in VARIANTS {
        let root = directory();
        let engine = Engine::fixture(root.path(), mapping).await;
        let mut k = 0;
        let mut round = 0;
        while k + 3 <= all.len() {
            // 1..3 events per learn request, as the coordinator batches them.
            let events: Vec<Value> = (k..k + 3).map(|i| engine_event(&all, i)).collect();
            let response = engine
                .send(request(
                    "internal.mapping.learn",
                    Some("a"),
                    json!({"events": events}),
                ))
                .await;
            assert_eq!(response.status, Status::Committed, "{:?}", response.error);
            k += 3;
            round += 1;
            if round % 3 != 0 {
                continue;
            }
            engine
                .store
                .flush(std::time::Duration::from_secs(10))
                .await
                .unwrap();
            let live = engine.fingerprint().await;
            let image = directory();
            let copy = image.path().join("kill");
            copy_dir(root.path(), &copy);
            let reopened = Engine::open(&copy, mapping);
            let after = reopened.fingerprint().await;
            reopened.stop();
            assert_eq!(after, live, "{mapping:?} after {k} memories");
        }
        engine.stop();
    }
}
