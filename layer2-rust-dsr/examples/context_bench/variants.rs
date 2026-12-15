//! The mapping arms: each variant taught on the learn events, the same
//! variant never taught, each read two ways (activation against activation,
//! and its readout against raw embeddings), its costs, its size as events
//! accumulate, and its determinism.
use super::arms::{evaluate, Scorer};
use super::data::Corpus;
use super::report::{summarize, Arm, Seeded};
use super::score::spread;
use super::task::Step;
use super::Round;
use mfn_layer2_dsr::v2::mapping::{Event, Mapping};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Instant;

/// Learning events after which the size is read (cumulative, resampled):
/// by default, and with `long` (the 100,000-event point is most of a run).
pub const SHORT_CURVE: [usize; 3] = [0, 1_000, 10_000];
pub const LONG_CURVE: [usize; 4] = [0, 1_000, 10_000, 100_000];

/// A mapping seen through the bench: activations compared by cosine.
pub struct Activations<'a, M: Mapping>(pub &'a M);

impl<M: Mapping> Scorer for Activations<'_, M> {
    fn query(&self, input: &[f32], context: &[&[f32]]) -> Vec<f32> {
        self.0.activate(input, context).values().to_vec()
    }

    fn candidate(&self, vector: &[f32]) -> Vec<f32> {
        self.0.activate(vector, &[]).values().to_vec()
    }
}

/// A mapping's readout searched the way layer 1 searches: plain cosine of
/// the one readout pattern against every raw stored embedding.
pub struct Readout<'a, M: Mapping>(pub &'a M);

impl<M: Mapping> Scorer for Readout<'_, M> {
    fn query(&self, input: &[f32], context: &[&[f32]]) -> Vec<f32> {
        let pattern = self.0.readout(input, context);
        pattern.expect("bench embeddings are checked on load")
    }

    fn candidate(&self, vector: &[f32]) -> Vec<f32> {
        vector.to_vec()
    }

    fn alone(&self, vector: &[f32]) -> Vec<f32> {
        self.query(vector, &[])
    }
}

pub fn teach<M: Mapping>(mapping: &mut M, corpus: &Corpus, events: &[Step]) {
    let vector = |index: usize| corpus.vectors[index].as_slice();
    for step in events {
        let context: Vec<&[f32]> = step.context.iter().map(|&i| vector(i)).collect();
        let used: Vec<&[f32]> = step.used.iter().map(|&i| vector(i)).collect();
        mapping.learn(&Event {
            input: vector(step.input),
            context: &context,
            used: &used,
        });
    }
}

/// One read of a mapping: an input under a context.
type Read<'a> = dyn Fn(&[f32], &[&[f32]]) + 'a;

/// Microseconds per `activate` and per `readout` with context, over the
/// reported queries.
fn read_costs<M: Mapping>(mapping: &M, corpus: &Corpus, queries: &[Step]) -> [f64; 2] {
    let contexts: Vec<Vec<&[f32]>> = queries
        .iter()
        .map(|step| {
            step.context
                .iter()
                .map(|&i| corpus.vectors[i].as_slice())
                .collect()
        })
        .collect();
    let per_call = |read: &Read| {
        let started = Instant::now();
        for (step, context) in queries.iter().zip(&contexts) {
            read(&corpus.vectors[step.input], context);
        }
        started.elapsed().as_secs_f64() * 1e6 / queries.len() as f64
    };
    [
        per_call(&|input, context| {
            std::hint::black_box(mapping.activate(input, context));
        }),
        per_call(&|input, context| {
            let _ = std::hint::black_box(mapping.readout(input, context));
        }),
    ]
}

/// Both readings of one mapping on the reported split.
fn both_scores<M: Mapping>(mapping: &M, corpus: &Corpus, round: &Round) -> [Seeded; 2] {
    let scores = |scorer: &dyn Scorer| {
        let found = evaluate(scorer, corpus, &round.task, round.report, round.reported());
        summarize(&found)
    };
    [scores(&Activations(mapping)), scores(&Readout(mapping))]
}

#[derive(Default)]
struct Measured {
    taught: Vec<Seeded>,
    untaught: Vec<Seeded>,
    taught_readout: Vec<Seeded>,
    untaught_readout: Vec<Seeded>,
    activate_us: Vec<f64>,
    readout_us: Vec<f64>,
    learn_us: Vec<f64>,
    units: Vec<usize>,
    bytes: Vec<usize>,
}

fn measure<M: Mapping>(
    make: &dyn Fn(u64) -> M,
    corpus: &Corpus,
    rounds: &[Round],
    epochs: usize,
) -> Measured {
    let mut measured = Measured::default();
    for round in rounds {
        let [untaught, untaught_readout] = both_scores(&make(round.seed), corpus, round);
        measured.untaught.push(untaught);
        measured.untaught_readout.push(untaught_readout);
        let events = round.task.events(epochs, round.seed);
        let mut mapping = make(round.seed);
        let started = Instant::now();
        teach(&mut mapping, corpus, &events);
        measured
            .learn_us
            .push(started.elapsed().as_secs_f64() * 1e6 / events.len() as f64);
        let [taught, taught_readout] = both_scores(&mapping, corpus, round);
        measured.taught.push(taught);
        measured.taught_readout.push(taught_readout);
        let [activate_us, readout_us] = read_costs(&mapping, corpus, round.reported());
        measured.activate_us.push(activate_us);
        measured.readout_us.push(readout_us);
        let size = mapping.size();
        measured.units.push(size.units);
        measured.bytes.push(size.bytes);
        eprintln!("seed {}: variant done ({} units)", round.seed, size.units);
    }
    measured
}

/// What the size curve reads at each checkpoint, in this order.
const CURVE_FIELDS: [&str; 6] = [
    "bytes",
    "units",
    "accuracy_at_1",
    "no_harm_mrr",
    "readout_accuracy_at_1",
    "readout_no_harm_mrr",
];

/// One seed's `CURVE_FIELDS` after each checkpoint, cycling through the
/// round's events.
fn growth<M: Mapping>(
    make: &dyn Fn(u64) -> M,
    corpus: &Corpus,
    round: &Round,
    epochs: usize,
) -> Vec<[f64; 6]> {
    let events = round.task.events(epochs, round.seed);
    let mut mapping = make(round.seed);
    let (mut taught, mut curve) = (0usize, Vec::new());
    for &checkpoint in round.curve {
        while taught < checkpoint {
            let start = taught % events.len();
            let end = (start + checkpoint - taught).min(events.len());
            teach(&mut mapping, corpus, &events[start..end]);
            taught += end - start;
        }
        let size = mapping.size();
        let [seeded, read] = both_scores(&mapping, corpus, round);
        curve.push([
            size.bytes as f64,
            size.units as f64,
            seeded.hit,
            seeded.same_reciprocal,
            read.hit,
            read.same_reciprocal,
        ]);
    }
    curve
}

/// The size curve on every seed: mean and sd per checkpoint, and per seed.
fn growth_all<M: Mapping>(
    make: &dyn Fn(u64) -> M,
    corpus: &Corpus,
    rounds: &[Round],
    epochs: usize,
) -> Value {
    let curves: Vec<Vec<[f64; 6]>> = rounds
        .iter()
        .map(|round| growth(make, corpus, round, epochs))
        .collect();
    let checkpoints = rounds[0].curve;
    let summary = checkpoints.iter().enumerate().map(|(at, &events)| {
        let mut row = serde_json::Map::new();
        row.insert("events".into(), json!(events));
        for (field, name) in CURVE_FIELDS.iter().enumerate() {
            let values: Vec<f64> = curves.iter().map(|curve| curve[at][field]).collect();
            let (mean, sd) = spread(&values);
            row.insert((*name).into(), json!({"mean": mean, "sd": sd}));
        }
        Value::Object(row)
    });
    json!({
        "fields": CURVE_FIELDS, "checkpoints": checkpoints,
        "summary": summary.collect::<Vec<_>>(), "per_seed": curves,
    })
}

/// Two independent runs give identical bytes; save -> restore -> save too.
fn determinism<M: Mapping>(
    make: &dyn Fn(u64) -> M,
    corpus: &Corpus,
    round: &Round,
    epochs: usize,
) -> Value {
    let events = round.task.events(epochs, round.seed);
    let run = || {
        let mut mapping = make(round.seed);
        teach(&mut mapping, corpus, &events);
        mapping.save()
    };
    let (first, second) = (run(), run());
    let round_trip = M::restore(&first)
        .map(|m| m.save() == first)
        .unwrap_or(false);
    let digest: String = Sha256::digest(&first)[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    json!({"identical_runs": first == second, "save_restore_save_identical": round_trip, "sha256_prefix": digest})
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

/// Read and learn costs and the size after learning.
fn costs(measured: &Measured) -> Value {
    json!({
        "activate_us_mean": mean(&measured.activate_us),
        "readout_us_mean": mean(&measured.readout_us),
        "learn_us_mean": mean(&measured.learn_us),
        "units_after_learning": measured.units,
        "bytes_after_learning": measured.bytes,
    })
}

/// The taught arm and its never-taught control, each by activation and by
/// readout.
pub fn arms<M: Mapping>(
    name: &str,
    make: &dyn Fn(u64) -> M,
    corpus: &Corpus,
    rounds: &[Round],
    epochs: usize,
) -> [Arm; 4] {
    let measured = measure(make, corpus, rounds, epochs);
    let mut extra = costs(&measured);
    extra["size_curve"] = growth_all(make, corpus, rounds, epochs);
    extra["determinism_seed0"] = determinism(make, corpus, &rounds[0], epochs);
    [
        Arm {
            name: name.into(),
            role: "variant",
            seeds: measured.taught,
            extra,
        },
        Arm {
            name: format!("{name} never-taught"),
            role: "control",
            seeds: measured.untaught,
            extra: json!({}),
        },
        Arm {
            name: format!("{name} readout"),
            role: "variant",
            seeds: measured.taught_readout,
            extra: json!({"reading": "plain cosine of readout(x, context) to raw embeddings"}),
        },
        Arm {
            name: format!("{name} readout untaught"),
            role: "control",
            seeds: measured.untaught_readout,
            extra: json!({}),
        },
    ]
}

/// A variant changed for an ablation: its taught arm by activation and by
/// readout, reported apart and never gated.
pub fn ablation<M: Mapping>(
    name: &str,
    make: &dyn Fn(u64) -> M,
    corpus: &Corpus,
    rounds: &[Round],
    epochs: usize,
) -> Vec<Arm> {
    let [taught, _, readout, _] = arms(name, make, corpus, rounds, epochs);
    let ablated = |mut arm: Arm| {
        arm.role = "ablation";
        arm
    };
    vec![ablated(taught), ablated(readout)]
}

/// An ablation without the size curve: the taught arm by activation and by
/// readout, its costs, its size and its determinism, never gated.
pub fn ablation_light<M: Mapping>(
    name: &str,
    make: &dyn Fn(u64) -> M,
    corpus: &Corpus,
    rounds: &[Round],
    epochs: usize,
) -> Vec<Arm> {
    let measured = measure(make, corpus, rounds, epochs);
    let mut extra = costs(&measured);
    extra["determinism_seed0"] = determinism(make, corpus, &rounds[0], epochs);
    let arm = |name: String, seeds: Vec<Seeded>, extra: Value| Arm {
        name,
        role: "ablation",
        seeds,
        extra,
    };
    vec![
        arm(name.into(), measured.taught, extra),
        arm(
            format!("{name} readout"),
            measured.taught_readout,
            json!({}),
        ),
    ]
}
