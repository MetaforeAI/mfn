//! Multi-window pure structural sub-shape extraction for Format 5.
//! Given `node_count` vertices with `context_count = node_count - extends`,
//! each extension vertex `t` in `context_count..node_count` is extracted against
//! suffixes `k` (`min_span..=min(context_count, 4)`) ending at `context_count - 1`
//! that preserve all of `t`'s edges into the `full_k` context window.
use super::{AttachSig, ContextSig, Graph, ShapeKey, MAX_SUFFIX_K};
use std::collections::BTreeMap;

/// Maximum distinct shapes one Format-5 observation can emit:
/// `max_{c+e<=12, c>=1, e>=1} min(c, 4) * e = 4 * 8 = 32`.
pub const MAX_OBSERVE_SHAPES: usize = 32;

/// One structural shape key counted by an observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Increment {
    pub key: ShapeKey,
    pub times: u64,
}

/// Extracts all deterministic structural shape increments for an observation.
pub fn increments(graph: &Graph, extends: u16) -> Vec<Increment> {
    let context_count = graph.node_count().saturating_sub(extends);
    if context_count == 0 {
        return Vec::new();
    }
    let mut counts = BTreeMap::new();
    for target in context_count..graph.node_count() {
        collect_target(graph, context_count, target, &mut counts);
    }
    counts
        .into_iter()
        .map(|(key, times)| Increment { key, times })
        .collect()
}

fn collect_target(
    graph: &Graph,
    context_count: u16,
    target: u16,
    counts: &mut BTreeMap<ShapeKey, u64>,
) {
    let full_k = usize::from(context_count).min(MAX_SUFFIX_K);
    let start_full = context_count - full_k as u16;
    let Some(earliest) = (start_full..context_count).find(|&node| graph.adjacent(node, target))
    else {
        return;
    };
    let min_k = usize::from(context_count - earliest);
    let k_lo = if context_count == 1 { 1 } else { min_k.max(2) };
    for k in k_lo..=full_k {
        let start = context_count - k as u16;
        let Some(attach) = AttachSig::from_target(graph, start, k, target) else {
            continue;
        };
        let context = ContextSig::from_suffix(graph, start, k);
        let key = ShapeKey { context, attach };
        *counts.entry(key).or_insert(0) += 1;
    }
}
