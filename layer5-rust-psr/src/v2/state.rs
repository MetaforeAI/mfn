use super::{budget, shape::Table, Result, StoreError, StoreStats};
use mfn_core::v2::payload::PoolDescriptor;
use std::collections::HashMap;

pub(super) struct Pool {
    pub descriptor: PoolDescriptor,
    /// Fixed when the pool is created; journalled with it.
    pub budget: usize,
    pub table: Table,
    pub observations: u64,
    pub evicted: u64,
}

pub(super) struct State {
    pub pools: HashMap<String, Pool>,
    /// The store's charge plus every pool's reservation.
    pub reserved: usize,
    pub limit: usize,
    /// The budget a new pool is given.
    pub budget: usize,
}

impl State {
    pub fn new(limit: usize, budget: usize) -> Result<Self> {
        if budget::STORE_BYTES > limit {
            return Err(StoreError::Capacity);
        }
        Ok(Self {
            pools: HashMap::new(),
            reserved: budget::STORE_BYTES,
            limit,
            budget,
        })
    }
}

impl State {
    pub fn stats(&self) -> StoreStats {
        let pools = self.pools.values();
        StoreStats {
            pools: self.pools.len(),
            shapes: pools.clone().map(|pool| pool.table.shapes()).sum(),
            observations: pools.clone().map(|pool| pool.observations).sum(),
            evicted: pools.clone().map(|pool| pool.evicted).sum(),
            charged_bytes: budget::STORE_BYTES
                + pools.map(|pool| pool.table.bytes()).sum::<usize>(),
            reserved_bytes: self.reserved,
            maximum_bytes: self.limit,
        }
    }
}

impl State {
    /// After a restore: every pool's stored contexts hold at least one shape.
    pub fn restored(&self) -> Result<()> {
        for pool in self.pools.values() {
            pool.table.restored()?;
        }
        Ok(())
    }
}
