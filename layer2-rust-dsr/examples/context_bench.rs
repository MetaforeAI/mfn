//! Context awareness of layer 2 mappings (`v2::mapping`): a conjunctive test
//! that no additive mix of context and input can pass.
//!
//! Usage: `context_bench <vectors.json> [seeds (default 8)] [output dir
//! (default reports/bench)] [epochs (default 4)] [test|tune (default test)]
//! [sweep|long]`: `sweep` runs only the tune-split sweep of event
//! gravity's parameters; `long` adds the 100,000-event point to the size curve (most
//! of a run's time, so off by default). The vectors file holds
//! `{"docs": [[f32; D] x N], ...}`. Per seed: the documents form T + C
//! balanced clusters; T are topics, C supply contexts. A seeded Latin-square
//! rule f(context, topic) -> target topic makes the target unpredictable from
//! the context alone and from the topic alone. Mappings learn from events on
//! the learn half; queries use only held-out vectors (tune split for any
//! sweep, test split for every number reported). A query ranks the held-out
//! vectors of all topics by similarity of activate(x, context) to
//! activate(v, []); a variant's "readout" row ranks them instead by plain
//! cosine of readout(x, context) to the raw embedding v, which is all layer
//! 1 can compute at scale (one search vector per query). Every query is also
//! ranked against the whole store (all documents, all splits) for the
//! target topic's recall in the top 10 and 50. Controls that must fail:
//! every variant never taught (both readings), and a fixed linear mix of
//! input and context mean. Ablations (grown with gravity disabled, and with
//! the gravity pull unbounded) are measured and printed apart, never gated;
//! so are the gravity arms (`gravity`), on the full data and on the
//! scarce-pair condition (`scarce`). Writes one JSON file and prints the
//! tables. Exit 2 when a control passes (the bench is broken), 1
//! when no learned mapping passes, 0 otherwise.
#[path = "context_bench/arms.rs"]
mod arms;
#[path = "context_bench/data.rs"]
mod data;
#[path = "context_bench/gravity.rs"]
mod gravity;
#[path = "context_bench/report.rs"]
mod report;
#[path = "context_bench/scarce.rs"]
mod scarce;
#[path = "context_bench/score.rs"]
mod score;
#[path = "context_bench/sweep.rs"]
mod sweep;
#[path = "context_bench/task.rs"]
mod task;
#[path = "context_bench/variants.rs"]
mod variants;

use anyhow::{anyhow, bail, Context, Result};
use arms::{evaluate, LinearMix, Raw, Scorer};
use mfn_layer2_dsr::v2::mapping::grown::{Grown, GrownConfig};
use mfn_layer2_dsr::v2::mapping::sparse::{Sparse, SparseConfig};
use mfn_layer2_dsr::v2::mapping::MappingError;
use report::{summarize, Arm, Seeded};
use serde_json::json;
use task::{Part, Step, Task};

const TOPICS: usize = 8;
const CONTEXTS: usize = 4;
/// Context weights the linear-mix control is swept over, on the tune split.
const MIX_WEIGHTS: [f32; 8] = [0.0, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, f32::INFINITY];

struct Options {
    path: String,
    seeds: u64,
    output: String,
    epochs: usize,
    /// The split every reported number comes from: test, or tune while a
    /// parameter is being chosen.
    report: Part,
    /// Only the tune-split sweep of event gravity's parameters (`sweep`).
    sweep: bool,
    /// The size curve's checkpoints; `long` adds 100,000 events (the long
    /// series: most of a run's time).
    curve: &'static [usize],
}

fn options() -> Result<Options> {
    let arguments: Vec<String> = std::env::args().collect();
    let path = arguments.get(1).ok_or_else(|| {
        anyhow!(
            "usage: context_bench <vectors.json> [seeds] [output dir] [epochs] [test|tune] [sweep|long]"
        )
    })?;
    let number = |index: usize, default: u64| -> Result<u64> {
        arguments.get(index).map_or(Ok(default), |text| {
            text.parse()
                .with_context(|| format!("argument {index} must be a number"))
        })
    };
    Ok(Options {
        path: path.clone(),
        seeds: number(2, 8)?,
        output: match (arguments.get(3), std::env::var("MFN_REPORT_DIR")) {
            (Some(dir), _) => dir.clone(),
            (None, Ok(dir)) if !dir.is_empty() => format!("{dir}/bench"),
            _ => bail!("output dir argument or MFN_REPORT_DIR is required"),
        },
        epochs: usize::try_from(number(4, 4)?)?,
        report: match arguments.get(5).map(String::as_str) {
            None | Some("test") => Part::Test,
            Some("tune") => Part::Tune,
            Some(other) => bail!("the split must be test or tune, not {other}"),
        },
        sweep: arguments.get(6).is_some_and(|mode| mode == "sweep"),
        curve: match arguments.get(6).map(String::as_str) {
            None | Some("sweep") => &variants::SHORT_CURVE,
            Some("long") => &variants::LONG_CURVE,
            Some(other) => bail!("the last argument may be sweep or long, not {other}"),
        },
    })
}

/// A mapping built from one of the bench's fixed configurations.
fn valid<M>(built: Result<M, MappingError>) -> M {
    built.expect("the bench's configurations are valid")
}

/// One seed's task and its held-out queries.
struct Round {
    task: Task,
    tune: Vec<Step>,
    test: Vec<Step>,
    seed: u64,
    report: Part,
    /// The size curve's checkpoints, in events.
    curve: &'static [usize],
}

impl Round {
    /// The queries of the reported split.
    fn reported(&self) -> &[Step] {
        match self.report {
            Part::Tune => &self.tune,
            Part::Learn | Part::Test => &self.test,
        }
    }
}

fn round(corpus: &data::Corpus, seed: u64, options: &Options) -> Round {
    let members = data::clusters(corpus, TOPICS + CONTEXTS, seed);
    let task = Task {
        topics: TOPICS,
        contexts: CONTEXTS,
        rule: task::rule(TOPICS, CONTEXTS, seed),
        splits: data::splits(&members, seed),
    };
    let (tune, test) = (
        task.queries(Part::Tune, seed),
        task.queries(Part::Test, seed),
    );
    Round {
        task,
        tune,
        test,
        seed,
        report: options.report,
        curve: options.curve,
    }
}

fn reported_scores(scorer: &dyn Scorer, corpus: &data::Corpus, round: &Round) -> Seeded {
    summarize(&evaluate(
        scorer,
        corpus,
        &round.task,
        round.report,
        round.reported(),
    ))
}

/// The context weight with the best tune-split top-1, then its test scores.
fn linear_mix(corpus: &data::Corpus, round: &Round) -> (Seeded, f32) {
    let tuned = |weight: f32| {
        let mix = LinearMix {
            context_weight: weight,
        };
        summarize(&evaluate(
            &mix,
            corpus,
            &round.task,
            Part::Tune,
            &round.tune,
        ))
        .hit
    };
    let tuned: Vec<(f32, f64)> = MIX_WEIGHTS.iter().map(|&w| (w, tuned(w))).collect();
    let best = tuned
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0.0, |&(weight, _)| weight);
    let mix = LinearMix {
        context_weight: best,
    };
    (reported_scores(&mix, corpus, round), best)
}

fn main() -> Result<()> {
    let options = options()?;
    let corpus = data::load(&options.path)?;
    let rounds: Vec<Round> = (0..options.seeds)
        .map(|seed| round(&corpus, seed, &options))
        .collect();
    for round in &rounds {
        let events = round.task.events(options.epochs, round.seed);
        round
            .task
            .audit(&events)
            .map_err(|problem| anyhow!(problem))?;
    }
    if options.sweep {
        return sweep::sweep(&corpus, &rounds, options.epochs);
    }
    let mut arms = references(&corpus, &rounds);
    let dimensions = corpus.dimensions;
    let grown = |seed| valid(Grown::new(GrownConfig::for_dimensions(dimensions), seed));
    arms.extend(variants::arms(
        "grown",
        &grown,
        &corpus,
        &rounds,
        options.epochs,
    ));
    let sparse = |seed| valid(Sparse::new(SparseConfig::for_dimensions(dimensions), seed));
    arms.extend(variants::arms(
        "sparse",
        &sparse,
        &corpus,
        &rounds,
        options.epochs,
    ));
    arms.extend(ablations(&corpus, &rounds, options.epochs));
    arms.extend(gravity::full(&corpus, &rounds, options.epochs));
    let scarce = gravity::scarce_rows(&corpus, &rounds, options.epochs);
    print_tables(&arms);
    println!("scarce pairs (not gated):\n{}", scarce::header());
    scarce.iter().for_each(|row| println!("{}", row.line()));
    let scarce = gravity::scarce_json(&scarce, &rounds);
    finish(&options, &corpus, &rounds, &arms, scarce)
}

/// Grown with gravity disabled (no centre pull, no gravity links, no
/// spread), and grown with the pull unbounded (the rule before the pull
/// budget). Reported apart, never gated.
fn ablations(corpus: &data::Corpus, rounds: &[Round], epochs: usize) -> Vec<Arm> {
    let config = GrownConfig {
        gravity: 0.0,
        spread: 0.0,
        ..GrownConfig::for_dimensions(corpus.dimensions)
    };
    let no_gravity = |seed| valid(Grown::new(config, seed));
    let mut arms = variants::ablation("grown no-gravity", &no_gravity, corpus, rounds, epochs);
    // f32::MAX, not infinity: a saved state holds finite floats only, and
    // pulled / f32::MAX rounds to zero, so the pull is the unbounded one.
    let unbounded = GrownConfig {
        pull_budget: f32::MAX,
        ..GrownConfig::for_dimensions(corpus.dimensions)
    };
    let before = |seed| valid(Grown::new(unbounded, seed));
    let name = "grown unbounded pull";
    arms.extend(variants::ablation(name, &before, corpus, rounds, epochs));
    arms
}

/// The gated arms' tables, then the ablations' and the gravity arms' apart.
fn print_tables(arms: &[Arm]) {
    let role = |name: &'static str| move |arm: &&Arm| arm.role == name;
    let gated: Vec<&Arm> = arms
        .iter()
        .filter(|a| !matches!(a.role, "ablation" | "gravity"))
        .collect();
    let ablated: Vec<&Arm> = arms.iter().filter(role("ablation")).collect();
    let gravity: Vec<&Arm> = arms.iter().filter(role("gravity")).collect();
    let groups = [
        ("", gated),
        ("ablation (not gated):\n", ablated),
        ("gravity, full data (not gated):\n", gravity),
    ];
    for (title, group) in groups {
        if group.is_empty() {
            continue;
        }
        println!("{title}{}", report::header());
        group.iter().for_each(|arm| println!("{}", arm.row()));
        println!("{}", report::recall_header());
        group
            .iter()
            .for_each(|arm| println!("{}", arm.recall_row()));
    }
}

/// Raw cosine and the linear-mix control, every seed.
fn references(corpus: &data::Corpus, rounds: &[Round]) -> Vec<Arm> {
    let (mut raw, mut mixed, mut chosen) = (Vec::new(), Vec::new(), Vec::new());
    for round in rounds {
        raw.push(reported_scores(&Raw, corpus, round));
        let (scores, weight) = linear_mix(corpus, round);
        mixed.push(scores);
        chosen.push(if weight.is_infinite() {
            json!("context only")
        } else {
            json!(weight)
        });
    }
    vec![
        Arm {
            name: "cosine".into(),
            role: "reference",
            seeds: raw,
            extra: json!({}),
        },
        Arm {
            name: "linear-mix".into(),
            role: "control",
            seeds: mixed,
            extra: json!({"context_weight_chosen_on_tune": chosen}),
        },
    ]
}

/// Seed 0's learn, tune and test sizes per cluster.
fn split_sizes(rounds: &[Round]) -> Vec<Vec<usize>> {
    let splits = rounds[0].task.splits.iter();
    splits
        .map(|s| vec![s.learn.len(), s.tune.len(), s.test.len()])
        .collect()
}

fn finish(
    options: &Options,
    corpus: &data::Corpus,
    rounds: &[Round],
    arms: &[Arm],
    scarce: serde_json::Value,
) -> Result<()> {
    let cosine_same = report::cosine_same_mrr(arms);
    let controls_failed = arms
        .iter()
        .filter(|a| a.role == "control")
        .all(|a| !a.passes());
    let passing: Vec<&str> = arms
        .iter()
        .filter(|a| a.role == "variant" && a.passes())
        .map(|a| a.name.as_str())
        .collect();
    let file = std::path::Path::new(&options.path).file_name();
    let sizes = split_sizes(rounds);
    let report = json!({
        "bench": "context_bench",
        "reported_split": format!("{:?}", options.report).to_lowercase(),
        "vectors": file.map(|name| name.to_string_lossy().into_owned()),
        "documents": corpus.vectors.len(),
        "dimensions": corpus.dimensions,
        "topics": TOPICS, "contexts": CONTEXTS, "seeds": options.seeds, "epochs": options.epochs,
        "context_items": task::CONTEXT_ITEMS, "used_items": task::USED_ITEMS,
        "seed0_cluster_learn_tune_test": sizes,
        "learning_events_seed0": rounds[0].task.events(options.epochs, 0).len(),
        "no_harm_margin_mrr": report::NO_HARM_MARGIN,
        "cosine_no_harm_mrr": cosine_same,
        "arms": arms.iter().map(|arm| arm.to_json(cosine_same)).collect::<Vec<_>>(),
        "controls_failed": controls_failed,
        "variants_passing": passing,
        "scarce_pairs": scarce,
    });
    println!("wrote {}", report::write(&options.output, &report)?);
    println!("controls failed as required: {controls_failed}; variants passing: {passing:?}");
    let code = if !controls_failed {
        2
    } else if passing.is_empty() {
        1
    } else {
        0
    };
    std::process::exit(code)
}
