//! Per-seed summaries, the across-seed table, the gates and the JSON file.
use super::arms::Scores;
use super::score::{beats_chance, spread, Outcome, RECALL_AT};
use anyhow::{Context, Result};
use serde_json::{json, Value};

/// No-harm: an arm's empty-context same-topic MRR may trail raw cosine's by
/// at most this much.
pub const NO_HARM_MARGIN: f64 = 0.05;

/// One arm on one seed's test split.
#[derive(Debug, Clone, Copy)]
pub struct Seeded {
    pub hit: f64,
    pub reciprocal: f64,
    pub chance_hit: f64,
    pub chance_reciprocal: f64,
    pub trials: usize,
    pub pair: f64,
    pub pair_chance: f64,
    pub pair_trials: usize,
    pub same_hit: f64,
    pub same_reciprocal: f64,
    /// Target-topic recall in the top `RECALL_AT`: reported pool, its
    /// chance, whole store, its chance.
    pub pool_recall: [f64; 2],
    pub pool_recall_chance: [f64; 2],
    pub store_recall: [f64; 2],
    pub store_recall_chance: [f64; 2],
}

fn mean_of(outcomes: &[Outcome], field: fn(&Outcome) -> f64) -> f64 {
    outcomes.iter().map(field).sum::<f64>() / outcomes.len() as f64
}

fn mean_recall(outcomes: &[Outcome], field: fn(&Outcome) -> [f64; 2]) -> [f64; 2] {
    let at = |i: usize| outcomes.iter().map(|o| field(o)[i]).sum::<f64>() / outcomes.len() as f64;
    [at(0), at(1)]
}

pub fn summarize(scores: &Scores) -> Seeded {
    let conjunctive = &scores.conjunctive;
    let pairs = scores.pairs.len() as f64;
    Seeded {
        hit: mean_of(conjunctive, |o| o.hit),
        reciprocal: mean_of(conjunctive, |o| o.reciprocal),
        chance_hit: mean_of(conjunctive, |o| o.chance_hit),
        chance_reciprocal: mean_of(conjunctive, |o| o.chance_reciprocal),
        trials: conjunctive.len(),
        pair: scores.pairs.iter().map(|p| p.0).sum::<f64>() / pairs,
        pair_chance: scores.pairs.iter().map(|p| p.1).sum::<f64>() / pairs,
        pair_trials: scores.pairs.len(),
        same_hit: mean_of(&scores.no_harm, |o| o.hit),
        same_reciprocal: mean_of(&scores.no_harm, |o| o.reciprocal),
        pool_recall: mean_recall(conjunctive, |o| o.recall),
        pool_recall_chance: mean_recall(conjunctive, |o| o.chance_recall),
        store_recall: mean_recall(&scores.store, |o| o.recall),
        store_recall_chance: mean_recall(&scores.store, |o| o.chance_recall),
    }
}

/// One arm across seeds, with whatever else it measured.
pub struct Arm {
    pub name: String,
    pub role: &'static str,
    pub seeds: Vec<Seeded>,
    pub extra: Value,
}

fn stat(arm: &Arm, field: impl Fn(&Seeded) -> f64) -> (f64, f64) {
    spread(&arm.seeds.iter().map(field).collect::<Vec<_>>())
}

impl Arm {
    /// Conjunctive: top-1 and the two-context check both beat chance.
    pub fn passes(&self) -> bool {
        let trials = self.seeds.iter().map(|s| s.trials).sum();
        let pair_trials = self.seeds.iter().map(|s| s.pair_trials).sum();
        let (hit, chance) = (stat(self, |s| s.hit).0, stat(self, |s| s.chance_hit).0);
        let (pair, pair_chance) = (stat(self, |s| s.pair).0, stat(self, |s| s.pair_chance).0);
        beats_chance(hit, chance, trials) && beats_chance(pair, pair_chance, pair_trials)
    }

    pub fn to_json(&self, cosine_same: f64) -> Value {
        let pair = |(mean, sd): (f64, f64)| json!({"mean": mean, "sd": sd});
        let same_reciprocal = stat(self, |s| s.same_reciprocal);
        let recall = |field: fn(&Seeded) -> [f64; 2]| -> Vec<Value> {
            (0..2).map(|i| pair(stat(self, |s| field(s)[i]))).collect()
        };
        json!({
            "name": self.name,
            "role": self.role,
            "conjunctive_passes": self.passes(),
            "accuracy_at_1": pair(stat(self, |s| s.hit)),
            "chance_accuracy_at_1": pair(stat(self, |s| s.chance_hit)),
            "mrr": pair(stat(self, |s| s.reciprocal)),
            "chance_mrr": pair(stat(self, |s| s.chance_reciprocal)),
            "two_context_both_right": pair(stat(self, |s| s.pair)),
            "chance_two_context": pair(stat(self, |s| s.pair_chance)),
            "no_harm_same_topic_accuracy_at_1": pair(stat(self, |s| s.same_hit)),
            "no_harm_same_topic_mrr": pair(same_reciprocal),
            "no_harm_holds": same_reciprocal.0 >= cosine_same - NO_HARM_MARGIN,
            "recall_at": RECALL_AT,
            "pool_target_recall": recall(|s| s.pool_recall),
            "pool_target_recall_chance": recall(|s| s.pool_recall_chance),
            "store_target_recall": recall(|s| s.store_recall),
            "store_target_recall_chance": recall(|s| s.store_recall_chance),
            "per_seed": self.seeds.iter().map(|s| json!({
                "accuracy_at_1": s.hit, "mrr": s.reciprocal, "two_context": s.pair,
                "no_harm_mrr": s.same_reciprocal, "queries": s.trials,
            })).collect::<Vec<_>>(),
            "extra": self.extra,
        })
    }
}

impl Arm {
    pub fn row(&self) -> String {
        let show = |field: fn(&Seeded) -> f64| {
            let (mean, sd) = stat(self, field);
            format!("{mean:.3}±{sd:.3}")
        };
        format!(
            "{:<24} {:>12} {:>6.3} {:>12} {:>6.3} {:>12} {:>6.3} {:>12} {:>12} {}",
            self.name,
            show(|s| s.hit),
            stat(self, |s| s.chance_hit).0,
            show(|s| s.reciprocal),
            stat(self, |s| s.chance_reciprocal).0,
            show(|s| s.pair),
            stat(self, |s| s.pair_chance).0,
            show(|s| s.same_hit),
            show(|s| s.same_reciprocal),
            if self.passes() { "PASS" } else { "fail" },
        )
    }
}

impl Arm {
    /// Target-topic recall at `RECALL_AT`: reported pool, then whole store.
    pub fn recall_row(&self) -> String {
        let show = |recall: fn(&Seeded) -> [f64; 2], chance: fn(&Seeded) -> [f64; 2]| {
            let cells = [0, 1].map(|i| {
                let (mean, sd) =
                    spread(&self.seeds.iter().map(|s| recall(s)[i]).collect::<Vec<_>>());
                let base = stat(self, |s| chance(s)[i]).0;
                format!("{mean:.3}±{sd:.3} ({base:.3})")
            });
            cells.join(" ")
        };
        format!(
            "{:<24} {} | {}",
            self.name,
            show(|s| s.pool_recall, |s| s.pool_recall_chance),
            show(|s| s.store_recall, |s| s.store_recall_chance),
        )
    }
}

pub fn recall_header() -> String {
    let [low, high] = RECALL_AT;
    format!(
        "{:<24} {:>20} {:>20} | {:>20} {:>20}   (chance)",
        "arm",
        format!("pool r@{low}"),
        format!("pool r@{high}"),
        format!("store r@{low}"),
        format!("store r@{high}")
    )
}

pub fn header() -> String {
    format!(
        "{:<24} {:>12} {:>6} {:>12} {:>6} {:>12} {:>6} {:>12} {:>12} conj",
        "arm", "acc@1", "chance", "MRR", "chance", "two-ctx", "chance", "same@1", "same MRR"
    )
}

pub fn cosine_same_mrr(arms: &[Arm]) -> f64 {
    let raw = arms.iter().find(|arm| arm.role == "reference");
    raw.map_or(0.0, |arm| stat(arm, |s| s.same_reciprocal).0)
}

/// UTC `YYYYMMDD-HHMMSS` from the system clock (civil-from-days).
pub fn stamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let (days, rest) = ((seconds / 86_400) as i64, seconds % 86_400);
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let (hour, minute, second) = (rest / 3600, rest % 3600 / 60, rest % 60);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

pub fn write(directory: &str, report: &Value) -> Result<String> {
    std::fs::create_dir_all(directory).with_context(|| format!("creating {directory}"))?;
    let path = format!("{directory}/context_bench-{}.json", stamp());
    let text = serde_json::to_string_pretty(report)?;
    std::fs::write(&path, text + "\n").with_context(|| format!("writing {path}"))?;
    Ok(path)
}
