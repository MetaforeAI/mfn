//! Gravity ablations, apart from the gated table, on the same seeds and
//! split: none (no pull, no co-firing links, no spread), code (the default:
//! a pull between the top units of one embedding's code, and its co-firing
//! links read through spread), event (an affinity between the units of an
//! event's different embeddings, borrowed by pairs short of evidence; code
//! gravity off), and both. Each on the full data (taught, both readings)
//! and on the scarce-pair condition.
use super::arms::{Raw, Scorer};
use super::data::Corpus;
use super::report::Arm;
use super::scarce::{self, Row, SCARCE_EVENTS};
use super::variants::{ablation_light, teach, Activations, Readout};
use super::{valid, Round};
use mfn_layer2_dsr::v2::mapping::grown::{Grown, GrownConfig};
use serde_json::{json, Value};

/// The default grown configuration with code gravity off: no pull, no
/// co-firing links, no spread.
pub fn without_code_gravity(dimensions: usize) -> GrownConfig {
    GrownConfig {
        gravity: 0.0,
        spread: 0.0,
        ..GrownConfig::for_dimensions(dimensions)
    }
}

/// Event gravity's Hebbian rate and borrow weight: the best grid point of
/// the tune-split sweep (`sweep`, 8 seeds, run 2026-11-12 on the commit
/// that added it). Every event grid point scored below no gravity there;
/// this is the least harmful one, not a gain.
const EVENT_GRAVITY: f32 = 0.3;
const BORROW: f32 = 0.25;

/// `config` with event gravity on.
fn with_event_gravity(config: GrownConfig) -> GrownConfig {
    GrownConfig {
        event_gravity: EVENT_GRAVITY,
        borrow: BORROW,
        ..config
    }
}

/// The gravity arms, by name.
pub fn configs(dimensions: usize) -> Vec<(&'static str, GrownConfig)> {
    let (none, code) = (
        without_code_gravity(dimensions),
        GrownConfig::for_dimensions(dimensions),
    );
    vec![
        ("grav none", none),
        ("grav code", code),
        ("grav event", with_event_gravity(none)),
        ("grav both", with_event_gravity(code)),
    ]
}

/// The full-data rows of every gravity arm, by activation and by readout.
pub fn full(corpus: &Corpus, rounds: &[Round], epochs: usize) -> Vec<Arm> {
    let mut arms = Vec::new();
    for (name, config) in configs(corpus.dimensions) {
        let make = move |seed| valid(Grown::new(config, seed));
        arms.extend(ablation_light(name, &make, corpus, rounds, epochs));
    }
    arms.into_iter()
        .map(|mut arm| {
            arm.role = "gravity";
            arm
        })
        .collect()
}

/// Reads `scorer` on one round's scarce queries.
fn read(
    scorer: &dyn Scorer,
    corpus: &Corpus,
    round: &Round,
    pairs: &[(usize, usize)],
) -> scarce::Scarce {
    let queries = round.reported();
    scarce::evaluate(scorer, corpus, &round.task, round.report, queries, pairs)
}

/// One gravity arm at one N: by activation and by readout.
pub fn scarce_at(
    name: &str,
    config: GrownConfig,
    corpus: &Corpus,
    rounds: &[Round],
    epochs: usize,
    keep: usize,
) -> [Row; 2] {
    let (mut activations, mut readouts) = (Vec::new(), Vec::new());
    for round in rounds {
        let pairs = scarce::pairs(&round.task, round.seed);
        let events = scarce::thin(round.task.events(epochs, round.seed), &pairs, keep);
        let mut mapping = valid(Grown::new(config, round.seed));
        teach(&mut mapping, corpus, &events);
        activations.push(read(&Activations(&mapping), corpus, round, &pairs));
        readouts.push(read(&Readout(&mapping), corpus, round, &pairs));
    }
    let row = |name: String, seeds| Row {
        name,
        events: Some(keep),
        seeds,
    };
    [
        row(name.into(), activations),
        row(format!("{name} readout"), readouts),
    ]
}

/// Raw cosine on the scarce queries (it learns nothing, so one row), then
/// every gravity arm at every N.
pub fn scarce_rows(corpus: &Corpus, rounds: &[Round], epochs: usize) -> Vec<Row> {
    let cosine = rounds.iter().map(|round| {
        let pairs = scarce::pairs(&round.task, round.seed);
        read(&Raw, corpus, round, &pairs)
    });
    let mut rows = vec![Row {
        name: "cosine".into(),
        events: None,
        seeds: cosine.collect(),
    }];
    for (name, config) in configs(corpus.dimensions) {
        for keep in SCARCE_EVENTS {
            eprintln!("scarce: {name}, N = {keep}");
            rows.extend(scarce_at(name, config, corpus, rounds, epochs, keep));
        }
    }
    rows
}

/// The scarce table's JSON, with what the condition is.
pub fn scarce_json(rows: &[Row], rounds: &[Round]) -> Value {
    let pairs = scarce::pairs(&rounds[0].task, rounds[0].seed);
    json!({
        "condition": "a seeded subset of (context, topic) pairs, one per topic, keeps only its first N learning events over all epochs; every other pair is taught in full; scores on the scarce pairs' held-out queries only",
        "events_per_scarce_pair": [0, 1, 2, 4, "all"],
        "scarce_pairs_seed0": pairs,
        "two_context": "the scarce query and each other context's query of the same input, both top-1 right",
        "drawn_to_input_marginal": "top-1 among the targets the input topic leads to under the other contexts",
        "rows": rows.iter().map(Row::to_json).collect::<Vec<_>>(),
    })
}
