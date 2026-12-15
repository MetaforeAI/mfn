//! Format-5 pure structural wire payloads and validated graph representation.
//! Layer 5 holds only vertex indices and typed edges (`then`, `together`):
//! zero Layer 2 codes, zero embeddings, zero memory IDs.
use super::ShapeError;
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

pub const OBSERVE: &str = "internal.shape.observe";
pub const COMPLETE: &str = "internal.shape.complete";

pub const MAX_OBSERVE_NODES: u16 = 12;
pub const MAX_CONTEXT_NODES: u16 = 8;
pub const MAX_CANDIDATES: u16 = 32;
pub const MAX_EDGES: usize = 64;
pub const MAX_TOP_K: usize = 32;
pub const MIN_SUPPORT: u64 = 2;

pub(crate) const OBSERVE_NODES: RangeInclusive<u16> = 2..=MAX_OBSERVE_NODES;
pub(crate) const OBSERVE_EDGES: RangeInclusive<usize> = 1..=MAX_EDGES;
const COMPLETE_CONTEXT: RangeInclusive<u16> = 1..=MAX_CONTEXT_NODES;
const COMPLETE_EDGES: RangeInclusive<usize> = 0..=MAX_EDGES;
const MAX_GRAPH_NODES: u16 = MAX_CONTEXT_NODES + MAX_CANDIDATES;

/// `then`: directed layer 4 transition (`from -> to`).
/// `together`: undirected layer 3 association (normalized to `min..max`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Then,
    Together,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub from: u16,
    pub to: u16,
    pub kind: EdgeKind,
}

impl Edge {
    /// Undirected `together` edges normalize to `(min, max)`; `then` keeps direction.
    pub fn normalized(self) -> Self {
        if self.kind == EdgeKind::Together && self.from > self.to {
            return Self {
                from: self.to,
                to: self.from,
                kind: self.kind,
            };
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObserveRequest {
    pub occurred_at_us: u64,
    pub node_count: u16,
    pub edges: Vec<Edge>,
    /// Nodes `0..(node_count - extends)` form context; `context_count..node_count` extend it.
    pub extends: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompleteRequest {
    pub context_count: u16,
    pub candidate_count: u16,
    pub edges: Vec<Edge>,
    pub top_k: usize,
}

/// One scored candidate completion of the given context subgraph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Completion {
    pub candidate: u16,
    pub kind: String,
    pub support: u64,
    pub score: f64,
}

/// Wire response for `internal.shape.complete`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompleteResponse {
    pub completions: Vec<Completion>,
    pub patterns: usize,
    pub observations: u64,
}

/// A validated, normalized structural graph with O(1) bitmask edge lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graph {
    node_count: u16,
    edges: Vec<Edge>,
    then_out: Vec<u64>,
    together: Vec<u64>,
}

impl ObserveRequest {
    /// # Errors
    /// `Bounds` when `node_count`, `extends`, or `edges` violate the Format-5 contract.
    pub fn graph(&self) -> Result<Graph, ShapeError> {
        if !OBSERVE_NODES.contains(&self.node_count) {
            return Err(ShapeError::Bounds("node_count"));
        }
        check_extends(self.extends, self.node_count)?;
        Graph::new(self.node_count, &self.edges, OBSERVE_EDGES)
    }
}

impl CompleteRequest {
    /// # Errors
    /// `Bounds` when `context_count`, `candidate_count`, `top_k`, or `edges` are out of bounds.
    pub fn graph(&self) -> Result<Graph, ShapeError> {
        if !COMPLETE_CONTEXT.contains(&self.context_count) {
            return Err(ShapeError::Bounds("context_count"));
        }
        if self.candidate_count > MAX_CANDIDATES {
            return Err(ShapeError::Bounds("candidate_count"));
        }
        if self.top_k == 0 || self.top_k > MAX_TOP_K {
            return Err(ShapeError::Bounds("top_k"));
        }
        let total = self.context_count + self.candidate_count;
        Graph::new(total, &self.edges, COMPLETE_EDGES)
    }
}

/// `extends` must be in `1..node_count`, leaving at least one context vertex.
///
/// # Errors
/// `Bounds("extends")` otherwise.
pub fn check_extends(extends: u16, node_count: u16) -> Result<(), ShapeError> {
    if extends == 0 || extends >= node_count {
        return Err(ShapeError::Bounds("extends"));
    }
    Ok(())
}

impl Graph {
    pub(crate) fn new(
        node_count: u16,
        edges: &[Edge],
        edge_bounds: RangeInclusive<usize>,
    ) -> Result<Self, ShapeError> {
        if node_count == 0 || node_count > MAX_GRAPH_NODES {
            return Err(ShapeError::Bounds("node_count"));
        }
        if !edge_bounds.contains(&edges.len()) {
            return Err(ShapeError::Bounds("edges"));
        }
        let count = usize::from(node_count);
        let mut graph = Self {
            node_count,
            edges: Vec::with_capacity(edges.len()),
            then_out: vec![0u64; count],
            together: vec![0u64; count],
        };
        for &raw in edges {
            graph.add(raw)?;
        }
        graph.edges.sort_unstable();
        graph.edges.dedup();
        Ok(graph)
    }

    fn add(&mut self, raw: Edge) -> Result<(), ShapeError> {
        if raw.from >= self.node_count || raw.to >= self.node_count || raw.from == raw.to {
            return Err(ShapeError::Bounds("edge"));
        }
        let edge = raw.normalized();
        let from = usize::from(edge.from);
        let to = usize::from(edge.to);
        match edge.kind {
            EdgeKind::Then => self.then_out[from] |= 1u64 << to,
            EdgeKind::Together => {
                self.together[from] |= 1u64 << to;
                self.together[to] |= 1u64 << from;
            }
        }
        self.edges.push(edge);
        Ok(())
    }
}

impl Graph {
    pub fn node_count(&self) -> u16 {
        self.node_count
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    pub fn has_then(&self, from: u16, to: u16) -> bool {
        to < self.node_count
            && self
                .then_out
                .get(usize::from(from))
                .is_some_and(|mask| (mask >> to) & 1 != 0)
    }

    pub fn has_together(&self, a: u16, b: u16) -> bool {
        b < self.node_count
            && self
                .together
                .get(usize::from(a))
                .is_some_and(|mask| (mask >> b) & 1 != 0)
    }

    pub fn adjacent(&self, a: u16, b: u16) -> bool {
        self.has_then(a, b) || self.has_then(b, a) || self.has_together(a, b)
    }
}
