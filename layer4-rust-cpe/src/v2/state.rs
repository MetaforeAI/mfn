use super::{graph::Graph, model::StoreStats, Result, StoreError};
use mfn_core::v2::payload::PoolDescriptor;
use std::collections::BTreeMap;

/// Bytes the state holds whatever its pools.
pub(super) const STATE_BASE: usize = 1024;

pub(super) struct Pool {
    pub descriptor: PoolDescriptor,
    pub graph: Graph,
    pub base_bytes: usize,
}

pub(super) struct State {
    pub pools: BTreeMap<String, Pool>,
    pub bytes: usize,
    pub limit: usize,
}

impl Pool {
    pub fn new(name: &str, descriptor: PoolDescriptor) -> Self {
        let base_bytes = 512 + name.len() + descriptor.vector_space.id.capacity();
        Self {
            descriptor,
            graph: Graph::default(),
            base_bytes,
        }
    }

    pub fn bytes(&self) -> usize {
        self.base_bytes + self.graph.counts().bytes()
    }
}

impl State {
    pub fn new(limit: usize) -> Result<Self> {
        let state = Self {
            pools: BTreeMap::new(),
            bytes: STATE_BASE,
            limit,
        };
        state.ensure(STATE_BASE)?;
        Ok(state)
    }

    pub fn stats(&self) -> StoreStats {
        let pools = self.pools.values();
        StoreStats {
            pools: self.pools.len(),
            memories: pools.clone().map(|pool| pool.graph.counts().known).sum(),
            transitions: pools
                .clone()
                .map(|pool| pool.graph.counts().pool.pairs)
                .sum(),
            sessions: pools.clone().map(|pool| pool.graph.counts().sessions).sum(),
            rows: pools.map(|pool| pool.graph.rows()).sum(),
            charged_bytes: self.bytes,
            maximum_bytes: self.limit,
            learned_state: "memory_transitions_v2",
        }
    }

    pub fn ensure(&self, next: usize) -> Result<()> {
        if next > self.limit {
            return Err(StoreError::Capacity);
        }
        Ok(())
    }
}

#[cfg(test)]
impl State {
    /// The byte total recomputed from what is held now; `bytes` must equal it.
    pub fn recount(&self) -> usize {
        STATE_BASE
            + self
                .pools
                .values()
                .map(|pool| pool.base_bytes + pool.graph.recount().bytes())
                .sum::<usize>()
    }
}
