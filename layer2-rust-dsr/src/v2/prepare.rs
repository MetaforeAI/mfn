use super::{
    budget,
    change::{Change, Mutation, Target},
    effect::Effect,
    index::Index,
    state::{Pool, State},
    Result, StoreError,
};
use mfn_core::v2::{payload::PoolDescriptor, validate_pool_id};

impl State {
    pub fn prepare(&mut self, effect: Effect) -> Result<Change> {
        match effect {
            Effect::PoolPut {
                pool_id,
                descriptor,
            } => self.pool_put(pool_id, descriptor),
            Effect::PoolDelete { pool_id } => self.pool_delete(pool_id),
            // A learn or discard is never prepared as a change: replay
            // applies its rows, or drops them.
            Effect::MappingLearn { .. } | Effect::MappingDiscard { .. } => {
                Err(StoreError::InvalidRecord)
            }
        }
    }
}

impl State {
    fn pool_put(&mut self, name: String, descriptor: PoolDescriptor) -> Result<Change> {
        validate_pool_id(&name)?;
        descriptor.vector_space.validate()?;
        if descriptor.capacity == 0 {
            return Err(StoreError::Capacity);
        }
        let old = self.pools.get(&name);
        if old.is_some_and(|pool| pool.descriptor.vector_space != descriptor.vector_space) {
            return Err(StoreError::Conflict);
        }
        let new_base = budget::pool(&name, &descriptor);
        let old_base = old.map_or(0, |pool| budget::pool(&name, &pool.descriptor));
        let (index, index_bytes) = Index::pools(&self.pools, old.is_none(), self.pool_index_bytes)?;
        let next_bytes =
            self.replacement(old_base + self.pool_index_bytes, new_base + index_bytes)?;
        let pool_bytes = old.map_or(new_base, |pool| pool.bytes - old_base + new_base);
        let fresh = old.is_none().then(|| Pool {
            descriptor: descriptor.clone(),
            bytes: pool_bytes,
            mapping: None,
            held: None,
            generation: 0,
        });
        Ok(Change {
            target: Target {
                name,
                next_bytes,
                pool_bytes,
            },
            mutation: Mutation::PoolPut(descriptor, fresh),
            index,
        })
    }
}

impl State {
    fn pool_delete(&mut self, name: String) -> Result<Change> {
        validate_pool_id(&name)?;
        let old_bytes = self.pools.get(&name).map_or(0, |pool| pool.bytes);
        let next_bytes = self.replacement(old_bytes, 0)?;
        Ok(Change {
            target: Target {
                name,
                next_bytes,
                pool_bytes: 0,
            },
            mutation: Mutation::PoolDelete,
            index: Index::Unchanged,
        })
    }
}
