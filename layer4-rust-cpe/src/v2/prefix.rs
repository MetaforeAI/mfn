//! Similarity- and identity-matched occurrence-prefix conditioning. Length one
//! uses the maintained pool transitions; lengths two through four require at least
//! two matched occurrences aggregated across all active sources. Matched
//! predecessor weights combine multiplicatively (`w_0 * ... * w_{L-2}`), matching
//! `experiments/layer4/cands.py` (`pred_power = 1`). All competing continuations of
//! the longest supported prefix are retained.
use super::{
    activation::MAX_CONTEXT_POSITIONS,
    graph::{Graph, RowKey, Transitions},
    reads::check_clock,
    Result, StoreError,
};
use mfn_core::v2::MemoryId;
use std::{collections::BTreeMap, time::Instant};

const MIN_SUPPORT: u64 = 2;
const MAX_EXAMINED: usize = 1 << 18;

/// Conditioned transitions for one prefix length (`2..=4`), aggregated across all
/// active sources, with matched context weight sums per `(source, target)`.
#[derive(Default)]
pub(super) struct Level {
    pub transitions: Transitions,
    weights: BTreeMap<(MemoryId, MemoryId), f64>,
    support: u64,
}

impl Level {
    fn add(&mut self, source: MemoryId, target: MemoryId, interval: Option<u64>, weight: f64) {
        self.transitions.add(source, target, interval);
        *self.weights.entry((source, target)).or_insert(0.0) += weight;
        self.support += 1;
    }

    /// Mean matched context weight across occurrences of `source -> target` at this level.
    pub fn weight(&self, source: MemoryId, target: MemoryId, n: u64) -> f64 {
        if n == 0 {
            return 0.0;
        }
        self.weights.get(&(source, target)).copied().unwrap_or(0.0) / n as f64
    }
}

/// Supported prefix levels (deepest first) collected across all active sources.
pub(super) struct Conditioned {
    /// Deepest requested prefix length: 1 with no context, else `1 + context.len()`.
    pub requested: usize,
    /// `(prefix_len, Level)` for each level `2..=requested` with `support >= MIN_SUPPORT`,
    /// ordered deepest first.
    pub levels: Vec<(usize, Level)>,
    /// Historical follower rows examined during prefix collection.
    pub examined: usize,
}

/// Up to `MAX_CONTEXT_POSITIONS` predecessors of `key` in its session, newest first.
/// Follows `row.follows` so a predecessor with no row of its own still participates.
fn predecessors(graph: &Graph, key: RowKey) -> Vec<MemoryId> {
    let mut out = Vec::with_capacity(MAX_CONTEXT_POSITIONS);
    for row in graph.lineage(Some(key)).take(MAX_CONTEXT_POSITIONS) {
        let Some(follow) = row.follows else {
            break;
        };
        out.push(follow.memory_id);
    }
    out
}

/// Legacy same-session context when caller omits `context`: predecessors of the
/// session's latest row when that memory is active, each weighted at `1.0`.
fn session_fallback(
    graph: &Graph,
    session: &str,
    active: &BTreeMap<MemoryId, f64>,
) -> Vec<BTreeMap<MemoryId, f64>> {
    let Some(key) = graph.latest_in(session) else {
        return Vec::new();
    };
    let Some(row) = graph.row(key) else {
        return Vec::new();
    };
    if !active.contains_key(&row.memory_id) {
        return Vec::new();
    }
    predecessors(graph, key)
        .into_iter()
        .map(|memory| BTreeMap::from([(memory, 1.0)]))
        .collect()
}

pub(super) fn collect(
    graph: &Graph,
    session: &str,
    active: &BTreeMap<MemoryId, f64>,
    query_context: &[BTreeMap<MemoryId, f64>],
    deadline: Instant,
) -> Result<Conditioned> {
    let fallback;
    let positions = if query_context.is_empty() {
        fallback = session_fallback(graph, session, active);
        fallback.as_slice()
    } else {
        query_context
    };
    if positions.first().is_none_or(BTreeMap::is_empty) {
        return Ok(Conditioned {
            requested: positions.len() + 1,
            levels: Vec::new(),
            examined: 0,
        });
    }
    let (levels, examined) = scan_levels(graph, active, positions, deadline)?;
    let supported = levels
        .into_iter()
        .enumerate()
        .rev()
        .filter(|(_, level)| level.support >= MIN_SUPPORT)
        .map(|(idx, level)| (idx + 2, level))
        .collect();
    Ok(Conditioned {
        requested: positions.len() + 1,
        levels: supported,
        examined,
    })
}

fn scan_levels(
    graph: &Graph,
    active: &BTreeMap<MemoryId, f64>,
    positions: &[BTreeMap<MemoryId, f64>],
    deadline: Instant,
) -> Result<(Vec<Level>, usize)> {
    let mut levels: Vec<Level> = (0..positions.len()).map(|_| Level::default()).collect();
    let mut examined = 0;
    for &source in active.keys() {
        for key in graph.followers_of(source) {
            check_clock(examined, deadline)?;
            if examined == MAX_EXAMINED {
                return Err(StoreError::Capacity);
            }
            examined += 1;
            record(graph, key, source, positions, &mut levels);
        }
    }
    Ok((levels, examined))
}

fn record(
    graph: &Graph,
    key: RowKey,
    source: MemoryId,
    positions: &[BTreeMap<MemoryId, f64>],
    levels: &mut [Level],
) {
    let Some(row) = graph.row(key) else {
        return;
    };
    let Some(follow) = row.follows else {
        return;
    };
    let Some(before) = graph.row_before(&row.session, source, key) else {
        return;
    };
    let actual = predecessors(graph, before);
    let mut weight = 1.0;
    for ((pred, wanted), level) in actual.iter().zip(positions).zip(levels.iter_mut()) {
        let Some(&pos_weight) = wanted.get(pred) else {
            break;
        };
        weight *= pos_weight;
        level.add(source, row.memory_id, follow.interval_us, weight);
    }
}
