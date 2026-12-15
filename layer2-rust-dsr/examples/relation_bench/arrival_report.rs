//! The arrival bench's verdicts, fixed before its first test-split run and
//! built only from the use bench's own thresholds (`report`):
//! - An arm PASSES (learns the relation) when, on the no-context probe, it
//!   passes condition 1 and condition 2 at `MAIN_EVENTS` P~Q events and
//!   strengthens from the first point of the curve to the last.
//! - Every control (shuffled partners, no co-arrival, cosine; every window)
//!   must fail condition 1 at `MAIN_EVENTS`; one that passes means the bench
//!   is wrong.
//! - Order: an arm is order-sensitive when Q's mean recall@10 changes from
//!   the original order to the reversed or the shuffled one by more than
//!   `ORDER_TOLERANCE` and by more than `SIGMAS` standard errors of the
//!   per-query (paired) change. Each order is a separately taught mapping,
//!   so the per-query |change| (also reported) holds the noise of another
//!   learning path; the rule asks for a shift of the mean.
//! - A false relation is wired when a loner (a distractor that co-arrived
//!   only by chance), as the target, passes condition 1.
//! - The answer, per variant: arrival alone teaches the relation when an
//!   arrival arm at the default window PASSES and no control passes.
//!
//! The in-conversation probe gets conditions 1 and 2 by the same rule; it is
//! reported beside the answer, not part of it.
use super::arms::Cost;
use super::arrival::GrainSample;
use super::arrival::{Variant, DEFAULT_WINDOW};
use super::arrival_run::{ArmCurve, Point};
use super::rank::{Stat, Tally};
use super::report::{relation_passes, specific, strengthens, ORDER_TOLERANCE, SIGMAS};
use super::MAIN_EVENTS;
use anyhow::{Context, Result};
use mfn_layer2_dsr::v2::mapping::provisional::PUBLISH_AFTER;
use serde_json::{json, Value};

/// The points of the curve the table shows.
const SHOWN: [usize; 5] = [1, 4, 16, 32, 64];

fn main_point(arm: &ArmCurve) -> &Point {
    let at = arm.events.iter().position(|&n| n == MAIN_EVENTS);
    &arm.points[at.expect("every arm has the main point")]
}

/// `Some(pass)` for an arm with a curve.
pub fn passes(arm: &ArmCurve) -> Option<bool> {
    let main = &main_point(arm).primary;
    let curve = arm.events.len() > 1;
    let grows = strengthens(
        &arm.points[0].primary,
        &arm.points[arm.points.len() - 1].primary,
    );
    curve.then(|| relation_passes(main) && specific(main) && grows)
}

/// The controls that pass condition 1; empty when the bench holds.
pub fn broken(arms: &[ArmCurve]) -> Vec<String> {
    let controls = arms.iter().filter(|arm| arm.spec.role == "control");
    let passing = controls.filter(|arm| relation_passes(&main_point(arm).primary));
    passing
        .map(|arm| format!("{} {}", arm.spec.name, arm.variant.name()))
        .collect()
}

/// Per variant: whether an arrival arm at the default window passes.
pub fn answer(arms: &[ArmCurve], variant: Variant) -> bool {
    let arrival = |arm: &&ArmCurve| {
        arm.spec.role == "arrival" && arm.spec.window == DEFAULT_WINDOW && arm.variant == variant
    };
    arms.iter()
        .filter(arrival)
        .any(|arm| passes(arm) == Some(true))
}

fn recall(tally: &Tally) -> Stat {
    tally.stat(|s| s[0])
}

/// The order check of one arm against its original-order arm.
struct OrderChange {
    mean_abs: f64,
    shift: f64,
    se: f64,
}

impl OrderChange {
    fn of(original: &Tally, other: &Tally) -> Self {
        let pairs = original.seeds.iter().flatten();
        let pairs = pairs.zip(other.seeds.iter().flatten());
        let changes: Vec<f64> = pairs.map(|(a, b)| b[0] - a[0]).collect();
        let count = changes.len().max(1) as f64;
        let shift = changes.iter().sum::<f64>() / count;
        let mean_abs = changes.iter().map(|c| c.abs()).sum::<f64>() / count;
        let variance = changes.iter().map(|c| (c - shift).powi(2)).sum::<f64>();
        let se = (variance / (count - 1.0).max(1.0)).sqrt() / count.sqrt();
        Self {
            mean_abs,
            shift,
            se,
        }
    }

    fn sensitive(&self) -> bool {
        self.shift.abs() > ORDER_TOLERANCE && self.shift.abs() > SIGMAS * self.se
    }
}

/// Every order arm against its original-order arm.
fn order_rows(arms: &[ArmCurve]) -> Vec<Value> {
    let original = |name: &str, variant: Variant| {
        let base = name.split(" order ").next().unwrap_or(name).to_string();
        let base = format!("{base} w={DEFAULT_WINDOW}");
        (arms.iter()).find(|arm| arm.spec.name == base && arm.variant == variant)
    };
    let orders = arms.iter().filter(|arm| arm.spec.role == "order");
    let row = |arm: &ArmCurve| {
        let base = original(&arm.spec.name, arm.variant)?;
        let found = OrderChange::of(&main_point(base).primary, &main_point(arm).primary);
        let flag = if found.sensitive() {
            "  ORDER-SENSITIVE"
        } else {
            ""
        };
        let (name, variant) = (&arm.spec.name, arm.variant.name());
        let (shift, se, mean_abs) = (found.shift, found.se, found.mean_abs);
        println!("  {name:44} {variant:6} change of the mean {shift:+.3} (se {se:.3}), mean |change| {mean_abs:.3}{flag}");
        Some(
            json!({"arm": name, "variant": variant, "change_of_mean": shift, "se": se,
            "mean_abs_change": mean_abs, "order_sensitive": found.sensitive()}),
        )
    };
    println!("order check at {MAIN_EVENTS} P~Q events (no-context probe, Q recall@10):");
    orders.filter_map(row).collect()
}

fn stat_json(stat: Stat) -> Value {
    json!({"mean": stat.mean, "sd_over_seeds": stat.sd, "se": stat.se})
}

fn mean(values: impl Iterator<Item = f64>) -> f64 {
    let values: Vec<f64> = values.collect();
    values.iter().sum::<f64>() / values.len().max(1) as f64
}

fn point_json(n: usize, point: &Point) -> Value {
    let costs = (!point.costs.is_empty()).then(|| {
        json!({"learn_us": mean(point.costs.iter().map(|c| c.learn_us)),
            "bytes": mean(point.costs.iter().map(|c| c.bytes as f64)),
            "units": mean(point.costs.iter().map(|c| c.units as f64))})
    });
    let count = |i: usize| mean(point.counts.iter().map(|c| c[i]));
    let (primary, inside, wrong) = (&point.primary, &point.conversation, &point.false_relation);
    json!({"pq_events_target": n, "pq_events_per_pair": count(0), "chance_events_per_topic_loner": count(1),
        "learn_events": count(2), "costs": costs, "grain": grain_json(&point.costs),
        "recall_at_10": stat_json(recall(primary)), "chance": primary.stat(|s| s[1]).mean,
        "mean_rank": stat_json(primary.stat(|s| s[2])), "mean_rank_chance": primary.stat(|s| s[3]).mean,
        "false_pull": stat_json(primary.stat(|s| s[4])), "false_pull_chance": primary.stat(|s| s[5]).mean,
        "c1_pass": relation_passes(primary), "c2_pass": specific(primary),
        "in_conversation": {"recall_at_10": stat_json(recall(inside)), "chance": inside.stat(|s| s[1]).mean,
            "c1_pass": relation_passes(inside), "c2_pass": specific(inside)},
        "false_relation": {"recall_at_10": stat_json(recall(wrong)), "chance": wrong.stat(|s| s[1]).mean,
            "wired": relation_passes(wrong)}})
}

/// Over the seeds of a `grown` point: mean live, published and settled
/// units, the mean share of inputs won by a published unit, and how many
/// inputs count in each other live unit (pooled: min, median, max; mean
/// per seed under `PUBLISH_AFTER`). `null` for other variants.
fn grain_json(costs: &[Cost]) -> Value {
    let samples: Vec<&GrainSample> = costs.iter().filter_map(|c| c.grain.as_ref()).collect();
    if samples.is_empty() {
        return Value::Null;
    }
    let of = |f: &dyn Fn(&GrainSample) -> f64| mean(samples.iter().map(|s| f(s)));
    let mut counted: Vec<usize> = samples
        .iter()
        .flat_map(|s| s.grain.counted.clone())
        .collect();
    counted.sort_unstable();
    let under = |s: &GrainSample| {
        s.grain
            .counted
            .iter()
            .filter(|&&c| c < PUBLISH_AFTER)
            .count() as f64
    };
    json!({"live": of(&|s| s.grain.live as f64), "published": of(&|s| s.grain.published as f64),
        "settled": of(&|s| s.grain.settled as f64), "won_by_published": of(&|s| s.won_by_published),
        "counted": {"min": counted.first(), "median": counted.get(counted.len() / 2), "max": counted.last(),
            "units": counted.len(), "under_publish_after_per_seed": of(&under)}})
}

fn verdict(pass: bool) -> &'static str {
    if pass {
        "PASS"
    } else {
        "fail"
    }
}

fn print_row(arm: &ArmCurve) {
    let cells: Vec<String> = SHOWN
        .iter()
        .map(|n| {
            let at = arm.events.iter().position(|e| e == n);
            at.map_or("   -  ".into(), |at| {
                format!("{:.3}", recall(&arm.points[at].primary).mean)
            })
        })
        .collect();
    let main = main_point(arm);
    let grows = (arm.events.len() > 1).then(|| {
        strengthens(
            &arm.points[0].primary,
            &arm.points[arm.points.len() - 1].primary,
        )
    });
    let grows = grows.map_or("-", |g| if g { "yes" } else { "no" });
    let pass = passes(arm).map_or("-", verdict);
    let (inside, wrong) = (&main.conversation, &main.false_relation);
    let count = |i: usize| mean(main.counts.iter().map(|c| c[i]));
    println!("{:44} {:6} {} ({:.3}) {:3} {} {} {:4} | conv {:.3} {} | false {:.3} ({:.3}) {} n={:.0} | pq {:.1} learns {:.0}",
        arm.spec.name, arm.variant.name(), cells.join(" "), main.primary.stat(|s| s[1]).mean, grows,
        verdict(relation_passes(&main.primary)), verdict(specific(&main.primary)), pass,
        recall(inside).mean, verdict(relation_passes(inside)), recall(wrong).mean, wrong.stat(|s| s[1]).mean,
        if relation_passes(wrong) { "WIRED" } else { "no" }, count(1), count(0), count(2));
}

/// Prints the table and returns the JSON report.
pub fn report(arms: &[ArmCurve], seeds: u64, split: &str) -> Value {
    println!("arrival bench ({split} split, {seeds} seeds): Q recall@10 by P~Q events {SHOWN:?} (chance), strengthens, c1 c2 PASS at {MAIN_EVENTS};");
    println!("  in-conversation probe recall c1; loner (false relation) recall (chance) wired, chance events per (topic, loner); P~Q events per pair; learn events");
    for arm in arms {
        print_row(arm);
    }
    let orders = order_rows(arms);
    let rows: Vec<Value> = arms.iter().map(|arm| {
        let points: Vec<Value> = arm.events.iter().zip(&arm.points).map(|(&n, p)| point_json(n, p)).collect();
        json!({"arm": arm.spec.name, "role": arm.spec.role, "variant": arm.variant.name(), "window": arm.spec.window,
            "build": format!("{:?}", arm.spec.build), "pass": passes(arm), "points": points})
    }).collect();
    let broken = broken(arms);
    let answers =
        json!({"grown": answer(arms, Variant::Grown), "sparse": answer(arms, Variant::Sparse)});
    println!("controls that passed condition 1: {broken:?}; arrival alone teaches the relation: {answers}");
    json!({"arms": rows, "order_check": orders, "controls_that_passed": broken, "arrival_alone_passes": answers})
}

/// Writes `report` as `relation_bench-arrival-<split>-<unix seconds>.json`.
pub fn write(dir: &str, split: &str, report: &Value) -> Result<String> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {dir}"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let path = format!("{dir}/relation_bench-arrival-{split}-{stamp}.json");
    std::fs::write(&path, serde_json::to_string_pretty(report)?)
        .with_context(|| format!("writing {path}"))?;
    Ok(path)
}
