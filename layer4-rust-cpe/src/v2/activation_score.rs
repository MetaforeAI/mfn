//! Scoring for `internal.context.activate`. For each active memory `a` (weight `w`)
//! and each transition `a -> b` with `b` not in the session's context (an active `b`
//! is a successor like any other):
//! support = w * prefix_weight * p * confidence, p = n_ab / n_a,
//! confidence = n_ab / (n_ab + 2), contribution = support * timing (`timing`).
//! The index holds integers only; each becomes f64 once, here, and contributions
//! accumulate in memory-ID order (active source, then target), so the same index
//! and payload give the same bits.
use super::{
    activation::{Activation, Successor},
    graph::{Graph, Stats, Transitions},
    prefix::{self, Level},
    reads::check_clock,
    Result, StoreError,
};
use mfn_core::v2::MemoryId;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

/// Candidate successors one read may accumulate; past it the read refuses.
const MAX_CANDIDATES: usize = 1 << 18;

pub(super) struct Scoring<'a> {
    pub graph: &'a Graph,
    pub session: &'a str,
    pub weights: &'a BTreeMap<MemoryId, f64>,
    /// Similarity-weighted predecessor positions (0..=3, newest first).
    pub query_context: &'a [BTreeMap<MemoryId, f64>],
    /// The session's context (`context::of`): never a successor.
    pub session_context: &'a BTreeSet<MemoryId>,
    pub now_us: u64,
    pub deadline: Instant,
}

struct Candidate {
    score: f64,
    support_total: f64,
    timing: f64,
    evidence_count: u64,
    due: bool,
    via: MemoryId,
    best: f64,
    prefix: usize,
}

struct Contribution {
    via: MemoryId,
    score: f64,
    support: f64,
    timing: f64,
    n: u64,
    due: bool,
    prefix: usize,
}

struct IndexView<'a> {
    transitions: &'a Transitions,
    level: Option<&'a Level>,
    prefix: usize,
}

impl Scoring<'_> {
    pub fn score(&self, top_k: usize) -> Result<Activation> {
        let conditioned = prefix::collect(
            self.graph,
            self.session,
            self.weights,
            self.query_context,
            self.deadline,
        )?;
        let mut examined = conditioned.examined;
        for (prefix_len, level) in &conditioned.levels {
            let view = IndexView {
                transitions: &level.transitions,
                level: Some(level),
                prefix: *prefix_len,
            };
            let candidates = self.score_index(view, &mut examined)?;
            if !candidates.is_empty() {
                let backoff = backoff_reason(*prefix_len, conditioned.requested);
                return Ok(Activation::ranked(candidates, examined, top_k, backoff));
            }
        }
        let pool_view = IndexView {
            transitions: self.graph.pool(),
            level: None,
            prefix: 1,
        };
        let candidates = self.score_index(pool_view, &mut examined)?;
        let backoff = backoff_reason(1, conditioned.requested);
        Ok(Activation::ranked(candidates, examined, top_k, backoff))
    }

    fn elapsed(&self, time: u64) -> f64 {
        (i128::from(self.now_us) - i128::from(time)) as f64
    }
}

impl Scoring<'_> {
    fn score_index(
        &self,
        view: IndexView<'_>,
        examined: &mut usize,
    ) -> Result<BTreeMap<MemoryId, Candidate>> {
        let mut candidates = BTreeMap::new();
        for (&active, &weight) in self.weights {
            self.score_source(&view, active, weight, examined, &mut candidates)?;
        }
        Ok(candidates)
    }
}

impl Scoring<'_> {
    fn score_source(
        &self,
        view: &IndexView<'_>,
        active: MemoryId,
        weight: f64,
        examined: &mut usize,
        candidates: &mut BTreeMap<MemoryId, Candidate>,
    ) -> Result<()> {
        let total = view.transitions.total(active);
        if total == 0 {
            return Ok(());
        }
        let elapsed = self
            .graph
            .time_in(self.session, active)
            .map(|time| self.elapsed(time));
        for (target, stats) in view.transitions.targets(active) {
            check_clock(*examined, self.deadline)?;
            *examined += 1;
            if self.session_context.contains(&target) {
                continue;
            }
            if candidates.len() >= MAX_CANDIDATES && !candidates.contains_key(&target) {
                return Err(StoreError::Capacity);
            }
            let (timing_val, due) = timing(stats, elapsed);
            let prefix_weight = view
                .level
                .map_or(1.0, |level| level.weight(active, target, stats.n));
            let n = stats.n as f64;
            let support = weight * prefix_weight * (n / total as f64) * (n / (n + 2.0));
            let contribution = Contribution {
                via: active,
                score: support * timing_val,
                support,
                timing: timing_val,
                n: stats.n,
                due,
                prefix: view.prefix,
            };
            offer(candidates, target, contribution);
        }
        Ok(())
    }
}

fn backoff_reason(selected: usize, requested: usize) -> Option<String> {
    if requested == 1 {
        Some("no_context".into())
    } else if selected < requested {
        Some("insufficient_support".into())
    } else {
        None
    }
}

fn offer(
    candidates: &mut BTreeMap<MemoryId, Candidate>,
    target: MemoryId,
    contribution: Contribution,
) {
    let candidate = candidates.entry(target).or_insert(Candidate {
        score: 0.0,
        support_total: 0.0,
        timing: 1.0,
        evidence_count: 0,
        due: false,
        via: contribution.via,
        best: contribution.score,
        prefix: contribution.prefix,
    });
    candidate.score += contribution.score;
    candidate.support_total += contribution.support;
    candidate.timing = candidate.timing.max(contribution.timing);
    candidate.evidence_count += contribution.n;
    candidate.due |= contribution.due;
    if contribution.score > candidate.best {
        candidate.best = contribution.score;
        candidate.via = contribution.via;
    }
}

impl Activation {
    fn ranked(
        candidates: BTreeMap<MemoryId, Candidate>,
        examined: usize,
        top_k: usize,
        backoff: Option<String>,
    ) -> Self {
        let mut successors: Vec<Successor> = candidates
            .into_iter()
            .map(|(memory_id, candidate)| Successor {
                memory_id,
                score: candidate.score,
                via: candidate.via,
                evidence_count: candidate.evidence_count,
                due: candidate.due,
                prefix: candidate.prefix,
                support_total: candidate.support_total,
                timing: candidate.timing,
            })
            .collect();
        successors.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(a.memory_id.cmp(&b.memory_id))
        });
        successors.truncate(top_k);
        Self {
            successors,
            transitions_examined: examined,
            backoff,
        }
    }
}

/// How the time since the active memory's own time compares with the transition's
/// intervals. Without a known interval (or without the active memory's time):
/// neutral, 1.0 and not due. Otherwise 1.0 + exp(-z^2 / 2), with z the distance of
/// the elapsed time from the mean interval in standard deviations (population, floored
/// at 10 % of the mean and at 1 us); due when |z| <= 1.
pub(super) fn timing(stats: &Stats, elapsed_us: Option<f64>) -> (f64, bool) {
    let Some(elapsed) = elapsed_us else {
        return (1.0, false);
    };
    if stats.timed == 0 {
        return (1.0, false);
    }
    let count = stats.timed as f64;
    let mean = stats.sum_interval_us as f64 / count;
    let variance = (stats.sum_interval_sq as f64 / count - mean * mean).max(0.0);
    let deviation = variance.sqrt().max(0.1 * mean).max(1.0);
    let z = (elapsed - mean) / deviation;
    (1.0 + (-z * z / 2.0).exp(), z.abs() <= 1.0)
}
