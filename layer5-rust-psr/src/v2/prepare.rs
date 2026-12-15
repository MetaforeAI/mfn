//! Effects to changes: every validation and allocation happens in
//! `prepare`, before the journal admits the effect; `apply` cannot fail.
use super::{
    budget,
    effect::Effect,
    shape::{increments, Prepared, Table},
    state::{Pool, State},
    Result, StoreError,
};
use mfn_core::v2::{payload::PoolDescriptor, validate_pool_id};

pub(super) enum Change {
    PoolPut {
        name: String,
        descriptor: PoolDescriptor,
        budget: usize,
        reserved: usize,
    },
    PoolDelete {
        name: String,
        reserved: usize,
    },
    Observe {
        name: String,
        prepared: Prepared,
        seen_us: u64,
        evicted: u64,
    },
}

impl State {
    pub fn prepare(&mut self, effect: Effect) -> Result<Change> {
        match effect {
            Effect::PoolPut {
                pool_id,
                descriptor,
                budget_bytes,
            } => self.pool_put(pool_id, descriptor, budget_bytes),
            Effect::PoolDelete { pool_id } => self.pool_delete(pool_id),
            observe @ Effect::ShapeObserve { .. } => self.observe(observe),
        }
    }
}

impl State {
    fn observe(&mut self, effect: Effect) -> Result<Change> {
        let graph = effect.graph()?;
        let Effect::ShapeObserve {
            pool_id,
            occurred_at_us,
            extends,
            evicted,
            dropped,
            ..
        } = effect
        else {
            return Err(StoreError::InvalidRecord);
        };
        let pool = self
            .pools
            .get_mut(&pool_id)
            .ok_or(StoreError::PoolNotFound)?;
        let count = evicted.len() as u64;
        let prepared =
            pool.table
                .prepare(increments(&graph, extends), evicted, dropped, pool.budget)?;
        Ok(Change::Observe {
            name: pool_id,
            prepared,
            seen_us: occurred_at_us,
            evicted: count,
        })
    }
}

impl State {
    fn pool_put(
        &mut self,
        name: String,
        descriptor: PoolDescriptor,
        budget: usize,
    ) -> Result<Change> {
        validate_pool_id(&name)?;
        descriptor.vector_space.validate()?;
        if descriptor.capacity == 0 || !budget::valid_budget(budget) {
            return Err(StoreError::InvalidRecord);
        }
        let old = self.pools.get(&name);
        if old.is_some_and(|pool| {
            pool.descriptor.vector_space != descriptor.vector_space || pool.budget != budget
        }) {
            return Err(StoreError::Conflict);
        }
        let old_charge = old.map_or(0, |pool| budget::pool(&name, &pool.descriptor, budget));
        let reserved = (self.reserved - old_charge)
            .checked_add(budget::pool(&name, &descriptor, budget))
            .filter(|reserved| *reserved <= self.limit)
            .ok_or(StoreError::Capacity)?;
        if old.is_none() {
            self.pools
                .try_reserve(1)
                .map_err(|_| StoreError::Capacity)?;
        }
        Ok(Change::PoolPut {
            name,
            descriptor,
            budget,
            reserved,
        })
    }

    fn pool_delete(&mut self, name: String) -> Result<Change> {
        validate_pool_id(&name)?;
        let charge = self
            .pools
            .get(&name)
            .map_or(0, |pool| budget::pool(&name, &pool.descriptor, pool.budget));
        Ok(Change::PoolDelete {
            reserved: self.reserved - charge,
            name,
        })
    }
}

impl State {
    /// Installs a prepared change; a removed pool is handed back so that it
    /// is dropped after the state lock is released.
    pub fn apply(&mut self, change: Change) -> Option<Pool> {
        match change {
            Change::PoolPut {
                name,
                descriptor,
                budget,
                reserved,
            } => {
                self.reserved = reserved;
                match self.pools.get_mut(&name) {
                    Some(pool) => pool.descriptor = descriptor,
                    None => drop(self.pools.insert(name, fresh(descriptor, budget))),
                }
                None
            }
            Change::PoolDelete { name, reserved } => {
                self.reserved = reserved;
                self.pools.remove(&name)
            }
            Change::Observe {
                name,
                prepared,
                seen_us,
                evicted,
            } => {
                if let Some(pool) = self.pools.get_mut(&name) {
                    pool.table.apply(prepared, seen_us);
                    pool.observations += 1;
                    pool.evicted += evicted;
                }
                None
            }
        }
    }
}

fn fresh(descriptor: PoolDescriptor, budget: usize) -> Pool {
    Pool {
        descriptor,
        budget,
        table: Table::default(),
        observations: 0,
        evicted: 0,
    }
}

impl State {
    pub fn replay(&mut self, effect: Effect) -> Result<()> {
        let change = self.prepare(effect)?;
        drop(self.apply(change));
        Ok(())
    }
}
