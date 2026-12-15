//! The session's context for `internal.context.activate`: the turns a query in that
//! session is already in, never answered as successors (docs/contracts/v2-cpe-native.md).
//! The walk starts at the session's latest row and goes back along the transition
//! recorded into each row, within the session, as `internal.context.path` walks. The
//! latest memory is in the context; an earlier memory joins while the transition from
//! it to the newer one has an active end. At most `MAX_CONTEXT_NODES` memories join,
//! the latest included and a memory counted each time the walk meets it, whatever the
//! session holds.
use super::graph::Graph;
use mfn_core::v2::MemoryId;
use std::collections::{BTreeMap, BTreeSet};

const MAX_CONTEXT_NODES: usize = 8;

/// The context of `session` (an index key) for the active set `active`; empty for a
/// session without rows.
pub(super) fn of(
    graph: &Graph,
    session: &str,
    active: &BTreeMap<MemoryId, f64>,
) -> BTreeSet<MemoryId> {
    let mut context = BTreeSet::new();
    for current in graph
        .lineage(graph.latest_in(session))
        .take(MAX_CONTEXT_NODES - 1)
    {
        context.insert(current.memory_id);
        let Some(follow) = current.follows else {
            break;
        };
        let older = follow.memory_id;
        if !active.contains_key(&current.memory_id) && !active.contains_key(&older) {
            break;
        }
        context.insert(older);
    }
    context
}
