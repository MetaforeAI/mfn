//! `internal.context.path`: the memories that led to one memory, oldest first. A
//! read: it never mutates, and it does not depend on the session a caller is in.
//!
//! The walk starts at the memory's latest arrival and follows, backward, the
//! transition recorded into each memory when it arrived. A memory can arrive more
//! than once (in any session, or again under a new operation ID), so it can hold
//! several rows, each with at most one transition into it. The walk keeps to the
//! session of the starting row: each earlier memory is taken as it arrived in that
//! session, at its latest arrival recorded before the row the walk came from. Row
//! keys strictly decrease along the walk, and `max_nodes` bounds it.
use super::{graph::Graph, reads::check_clock, CpeStore, Result, StoreError};
use mfn_core::v2::{ContractError, MemoryId};
use serde::{Deserialize, Serialize};
use std::time::Instant;

pub(super) const OPERATION: &str = "internal.context.path";
const MIN_NODES: usize = 2;
pub(super) const MAX_NODES: usize = 16;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextPath {
    pub memory_id: MemoryId,
    pub max_nodes: usize,
}

/// One memory on a path; `interval_us` is the interval of the transition into it
/// from the entry before it: null for the first entry, and when it is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PathEntry {
    pub memory_id: MemoryId,
    pub interval_us: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Path {
    pub path: Vec<PathEntry>,
}

impl ContextPath {
    pub fn validate(&self) -> Result<()> {
        if !(MIN_NODES..=MAX_NODES).contains(&self.max_nodes) {
            return Err(StoreError::Contract(ContractError::Config(
                "path max_nodes is 2..=16",
            )));
        }
        Ok(())
    }
}

impl CpeStore {
    pub fn path(&self, name: &str, query: &ContextPath, deadline: Instant) -> Result<Path> {
        mfn_core::v2::validate_pool_id(name)?;
        query.validate()?;
        let state = self.read_until(deadline)?;
        let pool = state.pools.get(name).ok_or(StoreError::PoolNotFound)?;
        let path = walk(&pool.graph, query.memory_id, query.max_nodes);
        check_clock(0, deadline)?;
        Ok(Path { path })
    }
}

/// At most `max_nodes` entries, oldest first; empty for a memory no row names.
fn walk(graph: &Graph, memory: MemoryId, max_nodes: usize) -> Vec<PathEntry> {
    if !graph.knows(memory) {
        return Vec::new();
    }
    let mut newest_first = Vec::with_capacity(max_nodes);
    let rows = graph.lineage(graph.rows_of(memory).next_back());
    let mut current = memory;
    for row in rows.take(max_nodes - 1) {
        let Some(follow) = row.follows else { break };
        newest_first.push(PathEntry {
            memory_id: current,
            interval_us: follow.interval_us,
        });
        current = follow.memory_id;
    }
    newest_first.push(PathEntry {
        memory_id: current,
        interval_us: None,
    });
    newest_first.reverse();
    newest_first
}
