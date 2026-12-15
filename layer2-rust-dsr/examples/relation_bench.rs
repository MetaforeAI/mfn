//! Whether a layer 2 mapping learns the contextual relations between
//! concepts (`v2::mapping`), not the contents: a concept should bring the
//! concepts used together with it, also for memories it never saw.
//!
//! Usage: `relation_bench <vectors.json> [seeds (default 8)] [output dir
//! (or MFN_REPORT_DIR/bench)] [test|arrival|arrival-tune|arrival-why]`.
//! `test` is the default. `arrival` runs only the arrival bench (`arrival_report`:
//! layer 2 taught by memories arriving in conversations, no "used" report)
//! on the test split, `arrival-tune` the same on the tune split;
//! `arrival-why` prints why a few arrival arms learn what they learn
//! (`why`, tune split, no verdict). For exploring on the tune split only,
//! `ARRIVAL_ARMS` (comma-separated parts of arm names) keeps the arms
//! whose name holds one of them and `ARRIVAL_VARIANTS` (`grown`, `sparse`)
//! the variants; the report records both, and a filtered run's verdict
//! covers only the arms it ran. Also for exploring on the tune split:
//! `ARRIVAL_RHO_BIRTH` sets `grown`'s likeness threshold (nothing else; the
//! library's default is unchanged) and `ARRIVAL_CURVE` (comma-separated)
//! the P~Q events of each curve; the report records both, and for `grown`
//! what its units rest on (`Grown::grain`). The
//! vectors file holds `{"docs": [[f32; D] x N], ...}`. Per seed the
//! documents form 8 balanced k-means topics, each split 1/2 learn, 1/4 tune,
//! 1/4 test; three far pairs (P, Q) are co-used (learn items only), the two
//! remaining topics are loners, co-used only with themselves. Learning
//! events carry no context. Every number reported comes from held-out
//! vectors of the test split; parameters were chosen on the tune split.
//!
//! 1. Relation to unseen memories: a held-out item of P is the input; every
//!    held-out item is ranked by cosine to the arm's output; Q's recall@10
//!    and mean rank. 2. Specificity: the share of the top 10 from topics
//!    never co-used with P. 3. Strengthening: condition 1 at 1 to 64 events
//!    per pair. 4. Carried state: P, then n loner inputs, then a neutral
//!    one; Q's recall@10 among the topics the sequence did not touch, and
//!    its change when the prior inputs are shuffled. 5. Costs.
//!
//! Controls that must fail: plain cosine, item-level edges and the mappings
//! taught shuffled partners (condition 1), and each mapping limited to the last
//! 3 inputs (condition 4, n above 3). Exit 2 when a control passes, 1 when
//! neither mapping passes condition 1, 0 otherwise. Each arm has its own verdict.
#[path = "relation_bench/arms.rs"]
mod arms;
#[path = "relation_bench/arrival.rs"]
mod arrival;
#[path = "relation_bench/arrival_report.rs"]
mod arrival_report;
#[path = "relation_bench/arrival_run.rs"]
mod arrival_run;
#[path = "relation_bench/carry.rs"]
mod carry;
#[path = "relation_bench/conversation.rs"]
mod conversation;
#[path = "relation_bench/costs.rs"]
mod costs;
#[path = "context_bench/data.rs"]
mod data;
#[path = "relation_bench/rank.rs"]
mod rank;
#[path = "relation_bench/recall.rs"]
mod recall;
#[path = "relation_bench/relation.rs"]
mod relation;
#[path = "relation_bench/report.rs"]
mod report;
#[path = "context_bench/score.rs"]
mod score;
#[path = "relation_bench/why.rs"]
mod why;
#[path = "relation_bench/world.rs"]
mod world;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::json;
use world::World;

/// Events per pair at the main point (conditions 1, 2, 4 and 5).
pub const MAIN_EVENTS: usize = 32;
/// Condition 3's events per pair.
pub const CURVE: [usize; 7] = [1, 2, 4, 8, 16, 32, 64];
/// Condition 4's steps at which the window control must fail (n above 3).
const WINDOW_MUST_FAIL: [usize; 2] = [10, 20];

/// Which split of every topic a step draws from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Learn,
    Tune,
    Test,
}

struct Options {
    path: String,
    seeds: u64,
    output: String,
    mode: Mode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Test,
    /// The arrival bench on this split.
    Arrival(Part),
    /// The arrival diagnostic on the tune split.
    Why,
}

fn options() -> Result<Options> {
    let arguments: Vec<String> = std::env::args().collect();
    let usage = "usage: relation_bench <vectors.json> [seeds] [output dir] [test|arrival|arrival-tune|arrival-why]";
    let path = arguments.get(1).ok_or_else(|| anyhow!(usage))?;
    let seeds = arguments.get(2).map_or(Ok(8), |text| {
        text.parse().context("the seed count must be a number")
    })?;
    if seeds == 0 {
        bail!("at least one seed is required");
    }
    let mode = match arguments.get(4).map(String::as_str) {
        None | Some("test") => Mode::Test,
        Some("arrival") => Mode::Arrival(Part::Test),
        Some("arrival-tune") => Mode::Arrival(Part::Tune),
        Some("arrival-why") => Mode::Why,
        Some(other) => bail!("unknown mode {other}; {usage}"),
    };
    Ok(Options {
        path: path.clone(),
        seeds,
        output: match (arguments.get(3), std::env::var("MFN_REPORT_DIR")) {
            (Some(dir), _) => dir.clone(),
            (None, Ok(dir)) if !dir.is_empty() => format!("{dir}/bench"),
            _ => bail!("output dir argument or MFN_REPORT_DIR is required"),
        },
        mode,
    })
}

/// The controls of each condition that passed; empty when every one failed.
fn broken_controls(main: &[relation::ArmResult], carried: &[carry::CarryResult]) -> Vec<String> {
    let mut broken = Vec::new();
    for arm in main.iter().filter(|a| a.role == "control") {
        if report::relation_passes(&arm.tally) {
            broken.push(format!("{} passes condition 1", arm.name));
        }
    }
    for arm in carried.iter().filter(|a| a.role == "control") {
        for (at, steps) in carry::STEPS.iter().enumerate() {
            let must_fail = WINDOW_MUST_FAIL.contains(steps);
            if must_fail && report::carry_passes(&arm.steps[at].orders[0]) {
                broken.push(format!("{} passes condition 4 at n = {steps}", arm.name));
            }
        }
    }
    broken
}

/// Every condition on the test split, then the JSON report.
fn measured(
    options: &Options,
    corpus: &data::Corpus,
    worlds: &[(u64, World)],
) -> Result<(serde_json::Value, bool, Vec<String>)> {
    let curve: Vec<Vec<relation::ArmResult>> = CURVE
        .iter()
        .map(|&per_pair| {
            eprintln!("condition 1-3: {per_pair} events per pair");
            relation::run(corpus, worlds, Part::Test, per_pair)
        })
        .collect();
    let main_at = CURVE
        .iter()
        .position(|&e| e == MAIN_EVENTS)
        .expect("on the curve");
    eprintln!("condition 4");
    let carried = carry::run(corpus, worlds, Part::Test, MAIN_EVENTS);
    let relation_rows = report::relation_table(&curve[main_at]);
    let curve_rows = report::curve_table(&curve);
    let carry_rows = report::carry_table(&carried);
    let costs = costs::costs(corpus, worlds, MAIN_EVENTS);
    println!(
        "condition 5 (costs at {MAIN_EVENTS} events per pair): {}",
        serde_json::to_string_pretty(&costs)?
    );
    let broken = broken_controls(&curve[main_at], &carried);
    let any_passes = curve[main_at]
        .iter()
        .any(|arm| arm.role == "variant" && report::relation_passes(&arm.tally));
    let file = std::path::Path::new(&options.path).file_name();
    let report = json!({
        "bench": "relation_bench", "reported_split": "test",
        "vectors": file.map(|name| name.to_string_lossy().into_owned()),
        "documents": corpus.vectors.len(), "dimensions": corpus.dimensions, "seeds": options.seeds,
        "topics": world::TOPICS, "pairs": world::PAIRS, "run": world::RUN, "nearest_excluded": world::NEAREST_EXCLUDED,
        "main_events_per_pair": MAIN_EVENTS, "window": recall::WINDOW,
        "thresholds": {"sigmas": report::SIGMAS, "c1_ratio": report::C1_RATIO, "c4_ratio": report::C4_RATIO,
            "order_tolerance": report::ORDER_TOLERANCE, "window_must_fail_at": WINDOW_MUST_FAIL},
        "condition_1_2": relation_rows, "condition_3": curve_rows, "condition_4": carry_rows,
        "condition_5": costs,
        "controls_that_passed": broken, "any_variant_passes_condition_1": any_passes,
    });
    Ok((report, any_passes, broken))
}

/// The arrival bench alone; exit 2 when a control passes.
fn arrived(options: &Options, corpus: &data::Corpus, worlds: &[(u64, World)], which: Part) -> ! {
    let split = if which == Part::Test { "test" } else { "tune" };
    let (specs, filter) = arrival_run::chosen(arrival_run::specs());
    let arms = arrival_run::run(specs, corpus, worlds, which);
    let mut report = arrival_report::report(&arms, options.seeds, split);
    report["filter"] = filter;
    report["bench"] = json!("relation_bench arrival");
    report["reported_split"] = json!(split);
    report["generator"] = json!({"side": conversation::SIDE, "distractors": conversation::DISTRACTORS,
        "default_window": arrival::DEFAULT_WINDOW, "other_windows": arrival::OTHER_WINDOWS,
        "events_per_pair": CURVE, "main_events_per_pair": MAIN_EVENTS});
    report["documents"] = json!(corpus.vectors.len());
    report["seeds"] = json!(options.seeds);
    let file = std::path::Path::new(&options.path).file_name();
    report["vectors"] = json!(file.map(|name| name.to_string_lossy().into_owned()));
    match arrival_report::write(&options.output, split, &report) {
        Ok(path) => println!("wrote {path}"),
        Err(error) => {
            eprintln!("{error:#}");
            std::process::exit(3)
        }
    }
    let broken = arrival_report::broken(&arms);
    std::process::exit(if broken.is_empty() { 0 } else { 2 })
}

fn main() -> Result<()> {
    let options = options()?;
    let corpus = data::load(&options.path)?;
    let worlds = (0..options.seeds)
        .map(|seed| World::new(&corpus, seed).map(|world| (seed, world)))
        .collect::<Result<Vec<_>>>()?;
    match options.mode {
        Mode::Arrival(which) => arrived(&options, &corpus, &worlds, which),
        Mode::Why => {
            why::explain(&arrival_run::explained(), &corpus, &worlds, Part::Tune);
            return Ok(());
        }
        Mode::Test => {}
    }
    let (report, any_passes, broken) = measured(&options, &corpus, &worlds)?;
    println!("wrote {}", report::write(&options.output, &report)?);
    if !broken.is_empty() {
        println!("THE BENCH IS WRONG: {broken:?}");
        std::process::exit(2);
    }
    println!("controls failed as required; any variant passes condition 1: {any_passes}");
    std::process::exit(if any_passes { 0 } else { 1 })
}
