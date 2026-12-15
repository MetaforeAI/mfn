//! Format-5 eviction journal frame bounds and deterministic recovery under eviction.
use super::*;
use crate::v2::{
    effect::Effect,
    shape::{AttachSig, ContextSig, ShapeKey, MAX_OBSERVE_BYTES, SHAPE_BYTES},
    MAX_POOL_BUDGET, MIN_POOL_BUDGET,
};
use mfn_persistence::{Journal, JournalConfig};

fn journalled(effect: &Effect) -> Vec<Effect> {
    let payload = effect.encode().unwrap();
    let temp = directory();
    let config = || JournalConfig {
        owner: "layer5".into(),
        ..Default::default()
    };
    let (mut journal, _) = Journal::open(temp.path(), config(), |_| Ok(())).unwrap();
    journal
        .admit(OperationId::new(), &payload, payload.clone(), |_| {})
        .unwrap();
    journal.shutdown(Duration::from_secs(5)).unwrap();
    drop(journal);
    let mut read = Vec::new();
    let (mut journal, _) = Journal::open(temp.path(), config(), |event| {
        read.push(Effect::decode(&event.payload).unwrap());
        Ok(())
    })
    .unwrap();
    journal.shutdown(Duration::from_secs(5)).unwrap();
    read
}

#[test]
fn worst_case_eviction_at_max_budget_round_trips_in_one_journal_frame() {
    let most = (MAX_POOL_BUDGET / 32 + MAX_OBSERVE_BYTES).div_ceil(SHAPE_BYTES);
    let attach = AttachSig::checked(0x204, 4).unwrap();
    let evicted: Vec<ShapeKey> = (0..most as u32)
        .map(|i| ShapeKey {
            context: ContextSig::checked(4, i & 0x3_FFFF).unwrap(),
            attach,
        })
        .collect();
    let dropped: Vec<ContextSig> = (0..most as u32)
        .map(|i| ContextSig::checked(4, i & 0x3_FFFF).unwrap())
        .collect();
    let effect = Effect::ShapeObserve {
        pool_id: "p".into(),
        occurred_at_us: 5,
        node_count: 4,
        edges: square_obs(5).edges,
        extends: 1,
        evicted: evicted.clone(),
        dropped: dropped.clone(),
    };
    let read = journalled(&effect);
    let [Effect::ShapeObserve {
        evicted: read_evicted,
        dropped: read_dropped,
        ..
    }] = read.as_slice()
    else {
        panic!("expected one observation");
    };
    assert!(*read_evicted == evicted && *read_dropped == dropped);
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

fn probes(store: &PsrStore) -> String {
    let mut out = format!("{:?}\n", store.stats());
    out += &format!(
        "sq: {:?}\n",
        complete(store, "p", &square_vs_zigzag_query(8))
    );
    for idx in (0..64u32).step_by(7) {
        let obs = unique_k4_obs(idx, 0);
        let req = CompleteRequest {
            context_count: 4,
            candidate_count: 1,
            edges: obs.edges,
            top_k: 4,
        };
        out += &format!("{idx}: {:?}\n", complete(store, "p", &req));
    }
    out
}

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

fn small_store(path: &std::path::Path) -> PsrStore {
    let config = StoreConfig {
        pool_budget_bytes: MIN_POOL_BUDGET,
        ..Default::default()
    };
    PsrStore::open(path, config).unwrap().0
}

async fn same_everywhere(mut store: PsrStore, path: &std::path::Path, seed: u64) {
    let live = probes(&store);
    let image = directory();
    let copy = image.path().join("kill");
    copy_dir(path, &copy);
    let mut killed = small_store(&copy);
    assert_eq!(probes(&killed), live, "seed {seed}: kill image");
    stop(&mut killed);
    stop(&mut store);
    drop(store);
    let mut store = small_store(path);
    assert_eq!(probes(&store), live, "seed {seed}: reopen");
    store.checkpoint().unwrap();
    stop(&mut store);
    drop(store);
    let mut store = small_store(path);
    assert_eq!(probes(&store), live, "seed {seed}: checkpoint then reopen");
    stop(&mut store);
}

#[tokio::test]
async fn random_format_5_observations_under_eviction_match_across_restarts() {
    for seed in 1..=3u64 {
        let temp = directory();
        let mut rng = Rng(seed * 104_729);
        let store = small_store(temp.path());
        create(&store, "p");
        let mut at = 1_000;
        let mut last = None;
        for step in 0..260 {
            at += 1 + rng.below(3);
            let req = match rng.below(5) {
                0 => square_obs(at),
                1 => zigzag_obs(at),
                _ => unique_k4_obs(rng.below(180) as u32, at),
            };
            last = Some(observe(&store, "p", &req));
            if step % 64 == 63 {
                committed(&store, last.as_ref().unwrap()).await;
            }
            if step == 130 {
                committed(&store, last.as_ref().unwrap()).await;
                store.checkpoint().unwrap();
            }
        }
        committed(&store, last.as_ref().unwrap()).await;
        assert!(store.stats().evicted > 0, "seed {seed}: no eviction");
        same_everywhere(store, temp.path(), seed).await;
    }
}
