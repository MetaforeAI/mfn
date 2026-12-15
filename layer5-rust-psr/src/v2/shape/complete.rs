//! Pure structural candidate scoring for `internal.shape.complete`.
//! For each candidate vertex `context_count + c`, searches suffixes from
//! `min(context_count, 4)` down to `1` (deepest match wins) requiring
//! `support >= MIN_SUPPORT`, abstaining when nothing learned matches.
use super::{
    classify, has_closure, AttachSig, Completion, ContextSig, Graph, ShapeError, Table,
    MAX_SUFFIX_K, MIN_SUPPORT,
};
use std::time::Instant;

/// Scores candidate vertices `context_count..(context_count + candidate_count)`
/// against the learned structural shape table.
///
/// # Errors
/// `Deadline` if the request deadline expires before completion finishes.
pub fn complete(
    table: &Table,
    graph: &Graph,
    context_count: u16,
    candidate_count: u16,
    top_k: usize,
    deadline: Instant,
) -> Result<Vec<Completion>, ShapeError> {
    let mut out = Vec::new();
    for candidate in 0..candidate_count {
        if Instant::now() >= deadline {
            return Err(ShapeError::Deadline);
        }
        let vertex = context_count + candidate;
        if let Some(found) = score_candidate(table, graph, context_count, vertex, candidate) {
            out.push(found);
        }
    }
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.support.cmp(&a.support))
            .then_with(|| a.candidate.cmp(&b.candidate))
    });
    out.truncate(top_k);
    Ok(out)
}

fn score_candidate(
    table: &Table,
    graph: &Graph,
    context_count: u16,
    vertex: u16,
    candidate: u16,
) -> Option<Completion> {
    let max_k = usize::from(context_count).min(MAX_SUFFIX_K);
    for k in (1..=max_k).rev() {
        let start = context_count - k as u16;
        let Some(attach) = AttachSig::from_target(graph, start, k, vertex) else {
            continue;
        };
        let context = ContextSig::from_suffix(graph, start, k);
        let Some((support, total)) = lookup_match(table, &context, k, attach) else {
            continue;
        };
        if support < MIN_SUPPORT || total == 0 {
            continue;
        }
        let kind = classify(k, attach);
        let score = score_of(k, has_closure(kind), support, total);
        return Some(Completion {
            candidate,
            kind: kind.to_owned(),
            support,
            score,
        });
    }
    None
}

fn lookup_match(
    table: &Table,
    context: &ContextSig,
    k: usize,
    attach: AttachSig,
) -> Option<(u64, u64)> {
    if let Some(exact) = table
        .lookup(context, &attach)
        .filter(|&(support, _)| support >= MIN_SUPPORT)
    {
        return Some(exact);
    }
    if k < 2 || attach.has_any_then(k) || attach.together_count(k) < 2 {
        return None;
    }
    let entry = table.entry(context)?;
    let leaf_mask = context.leaf_together_mask(k);
    let support = entry
        .shapes
        .iter()
        .filter(|(stored, _)| {
            let required = stored.bits() & leaf_mask;
            (stored.bits() & attach.bits()) == attach.bits()
                && (attach.bits() & required) == required
                && stored.has_any_then_from(k)
        })
        .fold(0u64, |acc, (_, stats)| acc.saturating_add(stats.support));
    (support >= MIN_SUPPORT).then_some((support, entry.total_observations))
}

fn score_of(k: usize, closure: bool, support: u64, total: u64) -> f64 {
    let bonus = specificity_bonus(k, closure);
    let s = support as f64;
    let t = total as f64;
    let reliability = s / (s + 2.0);
    let conditional = (s / t).min(1.0);
    bonus * reliability * conditional
}

fn specificity_bonus(k: usize, closure: bool) -> f64 {
    let base = match k {
        1 => 0.25,
        2 => 0.50,
        3 => 0.70,
        _ => 0.85,
    };
    if closure {
        base + 0.15
    } else {
        base
    }
}
