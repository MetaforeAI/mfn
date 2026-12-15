//! Applying a prepared change. Nothing here can fail: validation, capacity and the
//! deadline were checked in `prepare`. B-tree nodes are the only allocations.
use super::{
    effect::Effect,
    graph::{Row, RowKey},
    state::{Pool, State},
};
use mfn_core::v2::payload::PoolDescriptor;

pub(super) enum Mutation {
    Noop,
    /// A guarded forget whose guard is not the memory's evidence at its own journal
    /// position: it removes nothing. Admission refuses it (`EvidenceChanged`).
    Unmatched,
    PoolPut {
        descriptor: PoolDescriptor,
        fresh: Option<Box<Pool>>,
    },
    PoolDelete,
    Experienced {
        rows: Vec<(RowKey, Row)>,
    },
    /// The memory's rows go; the rows that follow it stay without that transition.
    Forget {
        rows: Vec<RowKey>,
        followers: Vec<RowKey>,
    },
}

pub(super) struct Change {
    pub name: String,
    pub effect: Effect,
    pub mutation: Mutation,
    /// An upper bound of the bytes held once applied, checked against the budget.
    pub next_bytes: usize,
}

/// What a change released, dropped by the caller once the locks are gone.
pub(super) type Retired = Option<Pool>;

impl State {
    pub fn apply(&mut self, change: Change) -> Retired {
        let Change {
            name,
            mutation,
            next_bytes,
            ..
        } = change;
        match mutation {
            Mutation::Noop | Mutation::Unmatched => None,
            Mutation::PoolPut { descriptor, fresh } => {
                self.apply_pool(name, descriptor, fresh);
                self.bytes = next_bytes;
                None
            }
            Mutation::PoolDelete => {
                let retired = self.pools.remove(&name);
                self.bytes = next_bytes;
                retired
            }
            Mutation::Experienced { rows } => {
                self.in_pool(&name, |pool| {
                    for (key, row) in rows {
                        pool.graph.insert(key, row);
                    }
                });
                None
            }
            Mutation::Forget { rows, followers } => {
                self.in_pool(&name, |pool| forget(pool, rows, followers));
                None
            }
        }
    }
}

impl State {
    /// Runs `change` on a prepared pool and charges exactly what it held after.
    fn in_pool(&mut self, name: &str, change: impl FnOnce(&mut Pool)) {
        let pool = self.pools.get_mut(name).expect("prepared pool");
        let before = pool.bytes();
        change(pool);
        self.bytes = self.bytes - before + pool.bytes();
    }
}

impl State {
    fn apply_pool(&mut self, name: String, descriptor: PoolDescriptor, fresh: Option<Box<Pool>>) {
        if let Some(pool) = fresh {
            self.pools.insert(name, *pool);
        } else {
            self.pools.get_mut(&name).expect("prepared pool").descriptor = descriptor;
        }
    }
}

fn forget(pool: &mut Pool, rows: Vec<RowKey>, followers: Vec<RowKey>) {
    for key in followers {
        pool.graph.unfollow(key);
    }
    for key in rows {
        pool.graph.remove(key);
    }
}
