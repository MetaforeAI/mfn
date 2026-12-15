//! The scarce-pair condition: a seeded subset of (context, topic) pairs is
//! given only N learning events while every other pair is taught in full;
//! scores are read on the scarce pairs' held-out queries alone. Reported
//! apart from the gated table, never gated.
//!
//! What can be expected at N = 0: under the Latin-square rule each context
//! permutes the topics and each topic meets a distinct target per context,
//! so the scarce pair's target is the one topic that neither its context
//! (with the other topics) nor its input topic (under the other contexts)
//! ever led to. Every association learned elsewhere points away from it;
//! nothing can be expected above chance there. `drawn` reads where the top
//! answer goes instead: the share of top-1 picks among the targets the
//! input topic led to under the other contexts (its marginal), with chance.
use super::arms::{rank, Scorer};
use super::data::Corpus;
use super::score::spread;
use super::task::{Part, Step, Task};
use mfn_layer2_dsr::v2::mapping::Stream;
use serde_json::{json, Value};
use std::collections::BTreeMap;

const SCARCE_DOMAIN: u64 = u64::from_le_bytes(*b"cb-scarc");
/// Every event kept: the same pairs fully taught, the reference row.
pub const ALL: usize = usize::MAX;
/// Learning events a scarce pair keeps, over all epochs.
pub const SCARCE_EVENTS: [usize; 5] = [0, 1, 2, 4, ALL];

/// N as shown: a count, "all", or "-" for an arm that learns nothing.
fn shown(events: Option<usize>) -> String {
    match events {
        None => "-".into(),
        Some(ALL) => "all".into(),
        Some(count) => count.to_string(),
    }
}

/// One scarce context per topic, balanced over the contexts: after a seeded
/// shuffle, topic `order[j]` is scarce under context `j mod contexts`.
/// Returns (context, topic) pairs, ascending.
pub fn pairs(task: &Task, seed: u64) -> Vec<(usize, usize)> {
    let mut stream = Stream::new(seed, SCARCE_DOMAIN);
    let mut order: Vec<usize> = (0..task.topics).collect();
    stream.shuffle(&mut order);
    let mut scarce: Vec<(usize, usize)> = order
        .iter()
        .enumerate()
        .map(|(j, &topic)| (j % task.contexts, topic))
        .collect();
    scarce.sort_unstable();
    scarce
}

/// `events` with each scarce pair cut to its first `keep` events; every
/// other event, and the order, unchanged.
pub fn thin(events: Vec<Step>, scarce: &[(usize, usize)], keep: usize) -> Vec<Step> {
    let mut seen: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let kept = events.into_iter().filter(|step| {
        let pair = (step.context_id, step.topic);
        if !scarce.contains(&pair) {
            return true;
        }
        let count = seen.entry(pair).or_insert(0);
        *count += 1;
        *count <= keep
    });
    kept.collect()
}

/// One arm on one seed's scarce queries.
#[derive(Debug, Clone, Copy, Default)]
pub struct Scarce {
    pub hit: f64,
    pub chance_hit: f64,
    pub trials: usize,
    /// The scarce query and one other context's query of the same input,
    /// both top-1 right; and its chance.
    pub pair: f64,
    pub pair_chance: f64,
    /// Top-1 among the input topic's other-context targets; and its chance.
    pub drawn: f64,
    pub drawn_chance: f64,
}

/// One query's outcomes: target hit, its chance, marginal draw, its chance.
type Judged = (f64, f64, f64, f64);

fn judge(
    probe: &[f32],
    candidates: &[Vec<f32>],
    pool: &[(usize, usize)],
    task: &Task,
    query: &Step,
) -> Judged {
    let target = task.rule[query.context_id][query.topic];
    let found = rank(probe, candidates, pool, query.input, |t| t == target)
        .expect("every target topic has held-out vectors");
    let marginal: Vec<usize> = (0..task.contexts)
        .filter(|&c| c != query.context_id)
        .map(|c| task.rule[c][query.topic])
        .collect();
    let drawn = rank(probe, candidates, pool, query.input, |t| {
        marginal.contains(&t)
    })
    .expect("every marginal topic has held-out vectors");
    (found.hit, found.chance_hit, drawn.hit, drawn.chance_hit)
}

/// Ranks every query of `which` (each input's scarce query and its other
/// contexts' queries) and scores the scarce ones.
pub fn evaluate(
    scorer: &dyn Scorer,
    corpus: &Corpus,
    task: &Task,
    which: Part,
    queries: &[Step],
    scarce: &[(usize, usize)],
) -> Scarce {
    let pool = task.pool(which);
    let candidates: Vec<Vec<f32>> = pool
        .iter()
        .map(|&(index, _)| scorer.candidate(&corpus.vectors[index]))
        .collect();
    let mut by_input: BTreeMap<usize, Vec<(bool, Judged)>> = BTreeMap::new();
    for query in queries {
        let context: Vec<&[f32]> = query
            .context
            .iter()
            .map(|&i| corpus.vectors[i].as_slice())
            .collect();
        let probe = scorer.query(&corpus.vectors[query.input], &context);
        let judged = judge(&probe, &candidates, &pool, task, query);
        let is_scarce = scarce.contains(&(query.context_id, query.topic));
        by_input
            .entry(query.input)
            .or_default()
            .push((is_scarce, judged));
    }
    collect(&by_input)
}

fn collect(by_input: &BTreeMap<usize, Vec<(bool, Judged)>>) -> Scarce {
    let (mut judged, mut paired) = (Vec::new(), Vec::new());
    for queries in by_input.values() {
        for &(_, scarce) in queries.iter().filter(|query| query.0) {
            judged.push(scarce);
            let others = queries.iter().filter(|query| !query.0);
            paired.extend(others.map(|&(_, other)| (scarce.0 * other.0, scarce.1 * other.1)));
        }
    }
    let mean =
        |values: &mut dyn Iterator<Item = f64>, count: usize| values.sum::<f64>() / count as f64;
    let (count, pairs) = (judged.len(), paired.len());
    Scarce {
        hit: mean(&mut judged.iter().map(|j| j.0), count),
        chance_hit: mean(&mut judged.iter().map(|j| j.1), count),
        trials: count,
        pair: mean(&mut paired.iter().map(|p| p.0), pairs),
        pair_chance: mean(&mut paired.iter().map(|p| p.1), pairs),
        drawn: mean(&mut judged.iter().map(|j| j.2), count),
        drawn_chance: mean(&mut judged.iter().map(|j| j.3), count),
    }
}

/// One row of the scarce table: an arm, a reading and N (none for an arm
/// that learns nothing), across seeds.
pub struct Row {
    pub name: String,
    pub events: Option<usize>,
    pub seeds: Vec<Scarce>,
}

/// A named reading of one seed's scarce scores.
type Field = (&'static str, fn(&Scarce) -> f64);

const FIELDS: [Field; 6] = [
    ("accuracy_at_1", |s| s.hit),
    ("chance_accuracy_at_1", |s| s.chance_hit),
    ("two_context_both_right", |s| s.pair),
    ("chance_two_context", |s| s.pair_chance),
    ("drawn_to_input_marginal", |s| s.drawn),
    ("chance_drawn", |s| s.drawn_chance),
];

impl Row {
    fn stat(&self, field: fn(&Scarce) -> f64) -> (f64, f64) {
        spread(&self.seeds.iter().map(field).collect::<Vec<_>>())
    }

    pub fn to_json(&self) -> Value {
        let mut row = serde_json::Map::new();
        row.insert("name".into(), json!(self.name));
        row.insert("events_per_scarce_pair".into(), json!(shown(self.events)));
        row.insert(
            "queries".into(),
            json!(self.seeds.iter().map(|s| s.trials).collect::<Vec<_>>()),
        );
        for (name, field) in FIELDS {
            let (mean, sd) = self.stat(field);
            row.insert(name.into(), json!({"mean": mean, "sd": sd}));
        }
        row.insert(
            "per_seed_accuracy_at_1".into(),
            json!(self.seeds.iter().map(|s| s.hit).collect::<Vec<_>>()),
        );
        Value::Object(row)
    }

    pub fn line(&self) -> String {
        let cell = |(value, chance): (usize, usize)| {
            let (mean, sd) = self.stat(FIELDS[value].1);
            format!("{mean:.3}±{sd:.3} ({:.3})", self.stat(FIELDS[chance].1).0)
        };
        let cells = [(0, 1), (2, 3), (4, 5)].map(cell);
        let events = shown(self.events);
        format!(
            "{:<26} {:>3} {:>20} {:>20} {:>20}",
            self.name, events, cells[0], cells[1], cells[2]
        )
    }
}

pub fn header() -> String {
    format!(
        "{:<26} {:>3} {:>20} {:>20} {:>20}",
        "arm (scarce pairs only)", "N", "acc@1 (chance)", "two-ctx (chance)", "drawn (chance)"
    )
}

#[cfg(test)]
mod tests {
    use super::super::task::{rule, Step, Task};
    use super::{pairs, thin};

    fn task(seed: u64) -> Task {
        Task {
            topics: 8,
            contexts: 4,
            rule: rule(8, 4, seed),
            splits: Vec::new(),
        }
    }

    fn step(context_id: usize, topic: usize, input: usize) -> Step {
        Step {
            context_id,
            topic,
            input,
            context: Vec::new(),
            used: Vec::new(),
        }
    }

    #[test]
    fn one_scarce_context_per_topic_balanced_over_contexts() {
        for seed in 0..8 {
            let scarce = pairs(&task(seed), seed);
            let mut topics: Vec<usize> = scarce.iter().map(|&(_, t)| t).collect();
            topics.sort_unstable();
            assert_eq!(topics, (0..8).collect::<Vec<_>>());
            for context in 0..4 {
                assert_eq!(scarce.iter().filter(|&&(c, _)| c == context).count(), 2);
            }
        }
        assert_ne!(pairs(&task(0), 0), pairs(&task(0), 1));
    }

    #[test]
    fn thinning_keeps_the_first_events_of_scarce_pairs_and_all_others() {
        let events: Vec<Step> = (0..12).map(|i| step(i % 2, 0, i)).collect();
        let kept = thin(events, &[(1, 0)], 2);
        let inputs: Vec<usize> = kept.iter().map(|s| s.input).collect();
        assert_eq!(inputs, vec![0, 1, 2, 3, 4, 6, 8, 10]);
        let none = thin((0..4).map(|i| step(1, 0, i)).collect(), &[(1, 0)], 0);
        assert!(none.is_empty());
    }
}
