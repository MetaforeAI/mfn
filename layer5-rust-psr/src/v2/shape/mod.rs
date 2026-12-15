//! Layer 5's Format-5 pure structural model.
//! Learns recurring L3 (`together`) + L4 (`then`) subgraph geometries over
//! unlabelled vertex indices — zero Layer 2 codes, zero embeddings, zero memory IDs.
mod apply;
mod canonical;
mod complete;
mod evict;
mod payload;
mod subshapes;
mod table;

pub use canonical::{
    classify, has_closure, AttachSig, ContextSig, ShapeKey, CONTEXT_KEY_BYTES, MAX_SUFFIX_K,
    SHAPE_KEY_BYTES,
};
pub use complete::complete;
pub use evict::select as select_victims;
pub use payload::{
    check_extends, CompleteRequest, CompleteResponse, Completion, Edge, EdgeKind, Graph,
    ObserveRequest, COMPLETE, MAX_CANDIDATES, MAX_CONTEXT_NODES, MAX_EDGES, MAX_OBSERVE_NODES,
    MAX_TOP_K, MIN_SUPPORT, OBSERVE,
};
pub(crate) use payload::{OBSERVE_EDGES, OBSERVE_NODES};
pub use subshapes::{increments, Increment, MAX_OBSERVE_SHAPES};
pub use table::{
    ContextEntry, Prepared, ShapeStats, Table, CONTEXT_BYTES, MAX_OBSERVE_BYTES, SHAPE_BYTES,
};

/// What an observation removes to fit its pool's budget: victims and emptied contexts.
pub type Eviction = (Vec<ShapeKey>, Vec<ContextSig>);

/// Plans an observation's eviction against the current table and pool budget.
///
/// # Errors
/// `Budget` when no eviction makes room (unreachable above `MIN_POOL_BUDGET`).
pub fn plan(
    table: &Table,
    graph: &Graph,
    extends: u16,
    budget: usize,
) -> Result<Eviction, ShapeError> {
    let increments = increments(graph, extends);
    let victims = select_victims(table, &increments, budget)?;
    let dropped = table.emptied(&increments, &victims)?;
    Ok((victims, dropped))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ShapeError {
    #[error("invalid structural context signature")]
    InvalidContext,
    #[error("invalid structural attachment signature")]
    InvalidAttach,
    #[error("field outside its bounds: {0}")]
    Bounds(&'static str),
    #[error("eviction does not match the stored shapes")]
    InvalidEviction,
    #[error("invalid stored shape row")]
    InvalidRow,
    #[error("pool shape budget exceeded")]
    Budget,
    #[error("request deadline exceeded")]
    Deadline,
}

#[cfg(test)]
mod tests;
