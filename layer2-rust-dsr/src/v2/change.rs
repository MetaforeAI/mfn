use super::{
    effect::Effect,
    index::Index,
    state::{Pool, State},
};
use mfn_core::v2::payload::PoolDescriptor;

pub(super) struct Target {
    pub name: String,
    pub next_bytes: usize,
    pub pool_bytes: usize,
}

pub(super) enum Mutation {
    PoolPut(PoolDescriptor, Option<Pool>),
    PoolDelete,
}

pub(super) struct Change {
    pub target: Target,
    pub mutation: Mutation,
    pub index: Index,
}

impl Change {
    pub fn effect(&self) -> Effect {
        let pool_id = self.target.name.clone();
        match &self.mutation {
            Mutation::PoolPut(descriptor, _) => Effect::PoolPut {
                pool_id,
                descriptor: descriptor.clone(),
            },
            Mutation::PoolDelete => Effect::PoolDelete { pool_id },
        }
    }
}

impl State {
    /// Prepared under the mutation gate. No fallible allocation or I/O here.
    /// Returns what it replaced, for the caller to free outside the locks.
    pub fn apply(&mut self, change: Change) -> Retired {
        let Target {
            name,
            next_bytes,
            pool_bytes,
        } = change.target;
        let index = self.apply_index(change.index);
        let pool = match change.mutation {
            Mutation::PoolPut(descriptor, fresh) => {
                self.apply_pool_put(name, descriptor, fresh, pool_bytes);
                None
            }
            Mutation::PoolDelete => self.pools.remove(&name),
        };
        self.bytes = next_bytes;
        (index, pool)
    }

    fn apply_pool_put(
        &mut self,
        name: String,
        descriptor: PoolDescriptor,
        fresh: Option<Pool>,
        bytes: usize,
    ) {
        if let Some(pool) = fresh {
            self.pools.insert(name, pool);
            return;
        }
        let pool = self.pools.get_mut(&name).expect("prepared pool");
        pool.descriptor = descriptor;
        pool.bytes = bytes;
    }

    fn apply_index(&mut self, index: Index) -> Index {
        match index {
            Index::Unchanged => Index::Unchanged,
            Index::Pools(mut prepared) => {
                self.pool_index_bytes = super::index::charge(&prepared);
                prepared.extend(self.pools.drain());
                Index::Pools(std::mem::replace(&mut self.pools, prepared))
            }
        }
    }
}

/// A replaced pool table and a deleted pool (with its mapping), dropped by
/// the caller outside the hot-state and journal locks.
pub(super) type Retired = (Index, Option<Pool>);
