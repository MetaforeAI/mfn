//! Randomized differential histories: arrivals, `memory.delete`, guarded forgets with
//! fresh and stale proofs, each admitted before or after the work ahead of it
//! commits, checkpoints and restarts. A plain model applies every admitted event in
//! journal order; the live store must equal it, and the store opened from a copy of
//! its files, after a checkpoint and after a restart must equal the live one.
use super::replica::{assert_replays, view, Rng};
use super::*;
use crate::v2::{EvidenceGuard, ForgetEvidence, StoreError};
use std::collections::{BTreeMap, BTreeSet};

struct ModelRow {
    memory: u64,
    follows: Option<u64>,
    session: u64,
}

/// The rows by (sequence, position), applied in journal order.
#[derive(Default)]
struct Model {
    rows: BTreeMap<(u64, usize), ModelRow>,
}

impl Model {
    fn arrive(&mut self, sequence: u64, session: u64, arrived: &[u64], previous: &[u64]) {
        for (position, &memory) in arrived.iter().enumerate() {
            let follows = match position {
                0 => previous.last().copied(),
                _ => Some(arrived[position - 1]),
            };
            let row = ModelRow {
                memory,
                follows,
                session,
            };
            self.rows.insert((sequence, position), row);
        }
    }
}

impl Model {
    /// `memory.delete`, and a guarded forget whose guard holds at its position
    /// (every row then present was admitted before it).
    fn remove(&mut self, memory: u64) {
        self.rows.retain(|_, row| row.memory != memory);
        for row in self.rows.values_mut() {
            if row.follows == Some(memory) {
                row.follows = None;
            }
        }
    }

    /// The sequences of the experiences that name `memory`, ascending.
    fn evidence(&self, memory: u64) -> Vec<u64> {
        let named = self
            .rows
            .iter()
            .filter(|(_, row)| row.memory == memory || row.follows == Some(memory));
        let sequences: BTreeSet<u64> = named.map(|(key, _)| key.0).collect();
        sequences.into_iter().collect()
    }
}

impl Model {
    /// The memories whose rows follow `memory`.
    fn followers(&self, memory: u64) -> BTreeSet<u64> {
        let rows = self.rows.values();
        let following = rows.filter(|row| row.follows == Some(memory));
        following.map(|row| row.memory).collect()
    }

    /// rows, memories, transitions, sessions.
    fn counts(&self) -> [usize; 4] {
        let (mut known, mut pairs, mut sessions) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for row in self.rows.values() {
            known.insert(row.memory);
            sessions.insert(row.session);
            if let Some(source) = row.follows {
                known.insert(source);
                pairs.insert((source, row.memory));
            }
        }
        [self.rows.len(), known.len(), pairs.len(), sessions.len()]
    }
}

fn counts(store: &CpeStore) -> [usize; 4] {
    let stats = store.stats();
    [
        stats.rows,
        stats.memories,
        stats.transitions,
        stats.sessions,
    ]
}

type Proof = (u64, EvidenceGuard, Vec<u64>);

/// How often the histories reached the cases the test is about.
#[derive(Default, Debug)]
struct Coverage {
    /// Guarded forgets admitted (their guard held).
    forgotten: usize,
    /// Guarded forgets refused because their proof was stale.
    refused: usize,
    /// Deletes of a memory that followed one whose forget was not yet committed.
    follower_deleted: usize,
    /// Forgets admitted while an earlier forget was not yet committed.
    forgets_overlapping: usize,
}

struct History {
    rng: Rng,
    clock: u64,
    model: Model,
    proofs: Vec<Proof>,
    pending: Vec<Receipt>,
    /// For each uncommitted forget, the memories that followed the forgotten one.
    unsettled: Vec<BTreeSet<u64>>,
    log: Vec<String>,
    coverage: Coverage,
}

impl History {
    fn new(seed: u64) -> Self {
        Self {
            rng: Rng(seed * 7919),
            clock: epoch(),
            model: Model::default(),
            proofs: Vec::new(),
            pending: Vec::new(),
            unsettled: Vec::new(),
            log: Vec::new(),
            coverage: Coverage::default(),
        }
    }
}

impl History {
    fn about(&self, what: &str) -> String {
        format!("{what}\n{}", self.log.join("\n"))
    }

    /// Commits now, or leaves the receipt pending so that later work is admitted
    /// before it commits; true when it was left pending.
    async fn settle(&mut self, store: &CpeStore, receipt: Receipt) -> bool {
        if self.rng.below(2) == 0 {
            commit(store, receipt).await;
            return false;
        }
        self.pending.push(receipt);
        true
    }
}

impl History {
    async fn commit_all(&mut self, store: &CpeStore) {
        for receipt in std::mem::take(&mut self.pending) {
            commit(store, receipt).await;
        }
        self.unsettled.clear();
    }

    async fn step(&mut self, store: &CpeStore) {
        match self.rng.below(100) {
            0..40 => self.arrive(store).await,
            40..55 => self.delete(store).await,
            55..68 => {
                let proof = self.inspect(store);
                if self.proofs.len() >= 6 {
                    self.proofs.remove(0);
                }
                self.proofs.push(proof);
            }
            68..90 => self.forget(store).await,
            90..95 => {
                self.log.push("checkpoint".into());
                store.checkpoint().unwrap();
            }
            _ => {
                self.log.push("commit all".into());
                self.commit_all(store).await;
            }
        }
    }
}

impl History {
    async fn arrive(&mut self, store: &CpeStore) {
        let session = self.rng.below(3);
        let count = 1 + self.rng.below(3) as usize;
        let arrived = self.rng.pick(count, &[]);
        let before = self.rng.below(3) as usize;
        let previous = self.rng.pick(before, &arrived);
        self.clock += SECOND * (1 + self.rng.below(5));
        let late = self.rng.below(8) == 0;
        let at = if late {
            self.clock - 7 * SECOND
        } else {
            self.clock
        };
        let observe = experience(&format!("s{session}"), &arrived, &previous, at);
        let receipt = store
            .admit_experience("a", &observe, OperationId::new(), deadline())
            .unwrap();
        self.log.push(format!(
            "{} arrive s{session} {arrived:?} after {previous:?} at {at}",
            receipt.sequence
        ));
        self.model
            .arrive(receipt.sequence, session, &arrived, &previous);
        self.settle(store, receipt).await;
    }
}

impl History {
    async fn delete(&mut self, store: &CpeStore) {
        let memory = 1 + self.rng.below(9);
        let receipt = store
            .admit_memory_delete("a", id(memory), OperationId::new())
            .unwrap();
        self.log
            .push(format!("{} delete {memory}", receipt.sequence));
        if self
            .unsettled
            .iter()
            .any(|followers| followers.contains(&memory))
        {
            self.coverage.follower_deleted += 1;
        }
        self.model.remove(memory);
        self.settle(store, receipt).await;
    }

    fn inspect(&mut self, store: &CpeStore) -> Proof {
        let memory = 1 + self.rng.below(9);
        let guard = store.inspect_evidence("a", id(memory), deadline());
        let guard = guard.unwrap_or_else(|error| panic!("{}", self.about(&format!("{error:?}"))));
        let evidence = self.model.evidence(memory);
        assert_eq!(
            guard.evidence_count as usize,
            evidence.len(),
            "{}",
            self.about("inspect")
        );
        self.log.push(format!("proof of {memory}: {evidence:?}"));
        (memory, guard, evidence)
    }
}

impl History {
    async fn forget(&mut self, store: &CpeStore) {
        let fresh = self.proofs.is_empty() || self.rng.below(2) == 0;
        let (memory, guard, proved) = if fresh {
            self.inspect(store)
        } else {
            let index = self.rng.below(self.proofs.len() as u64) as usize;
            self.proofs.swap_remove(index)
        };
        let holds = self.model.evidence(memory) == proved;
        let request = ForgetEvidence {
            memory_id: id(memory),
            guard,
        };
        let result = store.admit_forget_evidence("a", request, OperationId::new(), deadline());
        let what = format!("forget {memory} proved {proved:?} holds {holds}: {result:?}");
        self.log.push(what.clone());
        match (holds, result) {
            (true, Ok(receipt)) => {
                self.coverage.forgotten += 1;
                self.coverage.forgets_overlapping += usize::from(!self.unsettled.is_empty());
                let followers = self.model.followers(memory);
                self.model.remove(memory);
                if self.settle(store, receipt).await {
                    self.unsettled.push(followers);
                }
            }
            (false, Err(StoreError::EvidenceChanged)) => self.coverage.refused += 1,
            _ => panic!("{}", self.about(&what)),
        }
    }
}

#[tokio::test]
async fn random_histories_equal_the_journal_order_model_live_replayed_and_checkpointed() {
    let mut total = Coverage::default();
    for seed in 1..=32u64 {
        let root = directory();
        let mut store = open(root.path());
        create(&store, "a", 1000).await;
        let mut history = History::new(seed);
        for phase in 0..2 {
            for _ in 0..60 {
                history.step(&store).await;
            }
            history.commit_all(&store).await;
            let about = history.about(&format!("seed {seed} phase {phase}"));
            assert_eq!(counts(&store), history.model.counts(), "{about}");
            let now = history.clock + 10_000 * SECOND;
            assert_replays(&store, root.path(), now, &about).await;
            let live = view(&store, now);
            stop(&mut store);
            store = open(root.path());
            assert_eq!(view(&store, now), live, "{about}: restart differs");
            assert_eq!(counts(&store), history.model.counts(), "{about}");
        }
        stop(&mut store);
        total.forgotten += history.coverage.forgotten;
        total.refused += history.coverage.refused;
        total.follower_deleted += history.coverage.follower_deleted;
        total.forgets_overlapping += history.coverage.forgets_overlapping;
    }
    eprintln!("coverage over every seed: {total:?}");
    assert!(total.forgotten >= 300, "{total:?}");
    assert!(total.refused >= 90, "{total:?}");
    assert!(total.follower_deleted >= 25, "{total:?}");
    assert!(total.forgets_overlapping >= 180, "{total:?}");
}
