//! The verdicts (every threshold is a constant of the bench, stated before
//! the test split was run), the printed tables and the JSON report.
use super::carry::{CarryResult, ORDERS, STEPS};
use super::rank::{Stat, Tally};
use super::relation::ArmResult;
use super::score::beats_chance;
use super::{CURVE, MAIN_EVENTS};
use anyhow::{Context, Result};
use serde_json::{json, Value};

/// Condition 1: Q's recall@10 beats its chance by more than `SIGMAS`
/// standard errors (over every query of every seed), is at least
/// `C1_RATIO` times its chance, and Q's mean rank is below its chance.
pub const SIGMAS: f64 = 3.0;
pub const C1_RATIO: f64 = 2.0;
/// Condition 4: Q's recall@10 beats chance by `SIGMAS` standard errors and
/// is at least `C4_RATIO` times its chance.
pub const C4_RATIO: f64 = 1.5;
/// Not a sequential memory: with only the distractors shuffled (P's age
/// unchanged), Q's recall@10 changes by at most this on average.
pub const ORDER_TOLERANCE: f64 = 0.05;
/// A difference no larger than this is rounding, not an effect: an output
/// that ties every candidate scores chance exactly, with zero spread, and
/// two exact computations of that chance may differ in the last bits.
const ROUNDING: f64 = 1e-9;

fn above(tally: &Tally, value: usize, chance: usize, ratio: f64) -> bool {
    let lift = tally.stat(|s| s[value] - s[chance]);
    let (got, base) = (
        tally.stat(|s| s[value]).mean,
        tally.stat(|s| s[chance]).mean,
    );
    lift.mean > SIGMAS * lift.se + ROUNDING && got >= ratio * base
}

pub fn relation_passes(tally: &Tally) -> bool {
    above(tally, 0, 1, C1_RATIO) && tally.stat(|s| s[2]).mean < tally.stat(|s| s[3]).mean
}

/// Condition 2: the share of the top 10 from topics never co-used with P is
/// below its chance by more than `SIGMAS` standard errors.
pub fn specific(tally: &Tally) -> bool {
    let drop = tally.stat(|s| s[5] - s[4]);
    drop.mean > SIGMAS * drop.se + ROUNDING
}

pub fn carry_passes(tally: &Tally) -> bool {
    above(tally, 0, 1, C4_RATIO)
}

/// Condition 3: recall@10 at the last point of the curve exceeds the first
/// by more than `SIGMAS` combined standard errors.
pub fn strengthens(first: &Tally, last: &Tally) -> bool {
    let (a, b) = (first.stat(|s| s[0]), last.stat(|s| s[0]));
    b.mean - a.mean > SIGMAS * (a.se * a.se + b.se * b.se).sqrt() + ROUNDING
}

fn stat_json(stat: Stat) -> Value {
    json!({"mean": stat.mean, "sd_over_seeds": stat.sd, "se": stat.se})
}

fn verdict(pass: bool) -> &'static str {
    if pass {
        "PASS"
    } else {
        "fail"
    }
}

const FIELDS: [&str; 10] = [
    "recall_at_10",
    "recall_chance",
    "mean_rank",
    "mean_rank_chance",
    "false_pull",
    "false_pull_chance",
    "top1",
    "top1_chance",
    "first_q_reciprocal_rank",
    "first_q_reciprocal_rank_chance",
];

fn mean(values: impl Iterator<Item = f64>) -> f64 {
    let values: Vec<f64> = values.collect();
    values.iter().sum::<f64>() / values.len().max(1) as f64
}

/// One arm's statistics, verdicts and costs at the main point.
fn relation_json(arm: &ArmResult) -> Value {
    let t = &arm.tally;
    let stats: serde_json::Map<String, Value> = FIELDS
        .iter()
        .enumerate()
        .map(|(i, name)| ((*name).to_string(), stat_json(t.stat(|s| s[i]))))
        .collect();
    let (top1, top1_chance) = (t.stat(|s| s[6]).mean, t.stat(|s| s[7]).mean);
    let costs = (!arm.costs.is_empty()).then(|| {
        json!({
            "learn_us": mean(arm.costs.iter().map(|c| c.learn_us)),
            "bytes": mean(arm.costs.iter().map(|c| c.bytes as f64)),
            "units": mean(arm.costs.iter().map(|c| c.units as f64)),
        })
    });
    json!({
        "arm": arm.name, "role": arm.role, "queries": t.samples(), "stats": stats,
        "c1_pass": relation_passes(t), "c2_pass": specific(t),
        "top1_beats_chance_binomial": beats_chance(top1, top1_chance, t.samples()),
        "recall_us": mean(arm.read_us.iter().copied()), "costs": costs,
    })
}

pub fn relation_table(arms: &[ArmResult]) -> Vec<Value> {
    println!("conditions 1-2 at {MAIN_EVENTS} events per pair (test split; mean±sd over seeds, chance in brackets)");
    let titles = ["Q recall@10", "Q mean rank", "false pull", "top-1 is Q"];
    println!(
        "{:28} {:10} {:>20} {:>20} {:>20} {:>20}  c1   c2",
        "arm", "role", titles[0], titles[1], titles[2], titles[3]
    );
    for arm in arms {
        let t = &arm.tally;
        let cell = |v: usize| {
            let (s, chance) = (t.stat(|x| x[v]), t.stat(|x| x[v + 1]).mean);
            format!("{:.3}±{:.3} ({:.3})", s.mean, s.sd, chance)
        };
        let (c1, c2) = (verdict(relation_passes(t)), verdict(specific(t)));
        let cells = [cell(0), cell(2), cell(4), cell(6)];
        println!(
            "{:28} {:10} {:>20} {:>20} {:>20} {:>20}  {c1} {c2}",
            arm.name, arm.role, cells[0], cells[1], cells[2], cells[3]
        );
    }
    arms.iter().map(relation_json).collect()
}

pub fn curve_table(curve: &[Vec<ArmResult>]) -> Vec<Value> {
    println!(
        "condition 3: Q recall@10 by events per pair {CURVE:?} (test split; mean±sd over seeds)"
    );
    let mut out = Vec::new();
    for (index, arm) in curve[0].iter().enumerate() {
        let points: Vec<Stat> = curve
            .iter()
            .map(|at| at[index].tally.stat(|s| s[0]))
            .collect();
        let cells: Vec<String> = points
            .iter()
            .map(|p| format!("{:.3}±{:.3}", p.mean, p.sd))
            .collect();
        let grows = strengthens(&curve[0][index].tally, &curve[curve.len() - 1][index].tally);
        println!(
            "{:28} {}  {}",
            arm.name,
            cells.join(" "),
            if grows { "strengthens" } else { "flat" }
        );
        let chance = curve[0][index].tally.stat(|s| s[1]).mean;
        let points: Vec<Value> = points.into_iter().map(stat_json).collect();
        out.push(json!({"arm": arm.name, "role": arm.role, "events_per_pair": CURVE, "recall_at_10": points, "chance": chance, "strengthens": grows}));
    }
    out
}

pub fn carry_table(arms: &[CarryResult]) -> Vec<Value> {
    println!("condition 4: Q recall@10 after P then n loner inputs then a neutral one, n = {STEPS:?} (test split)");
    let mut out = Vec::new();
    for arm in arms {
        let mut cells = Vec::new();
        let mut steps = Vec::new();
        for (at, carried) in arm.steps.iter().enumerate() {
            let original = &carried.orders[0];
            let s = original.stat(|x| x[0]);
            let pass = carry_passes(original);
            let change: Vec<f64> = carried
                .change
                .iter()
                .map(|c| c.iter().sum::<f64>() / c.len() as f64)
                .collect();
            cells.push(format!(
                "{:.3}±{:.3} {} d{:.3}/{:.3}",
                s.mean,
                s.sd,
                verdict(pass),
                change[0],
                change[1]
            ));
            let orders: serde_json::Map<String, Value> = ORDERS
                .iter()
                .zip(&carried.orders)
                .map(|(name, tally)| ((*name).to_string(), stat_json(tally.stat(|x| x[0]))))
                .collect();
            let chance = original.stat(|x| x[1]).mean;
            steps.push(json!({"n": STEPS[at], "recall_at_10": orders, "chance": chance, "pass": pass,
                "mean_abs_change_distractors_shuffled": change[0], "mean_abs_change_all_shuffled": change[1],
                "order_insensitive": change[0] <= ORDER_TOLERANCE}));
        }
        println!("{:24} {:9} {}", arm.name, arm.role, cells.join(" | "));
        out.push(json!({"arm": arm.name, "role": arm.role, "steps": steps}));
    }
    println!(
        "  (dA/dB: mean |change| of Q recall@10 with distractors shuffled / everything shuffled)"
    );
    out
}

/// Writes `report` as `relation_bench-<unix seconds>.json` under `dir`.
pub fn write(dir: &str, report: &Value) -> Result<String> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {dir}"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let path = format!("{dir}/relation_bench-{stamp}.json");
    std::fs::write(&path, serde_json::to_string_pretty(report)?)
        .with_context(|| format!("writing {path}"))?;
    Ok(path)
}
