//! Every fallible step of a mutation, before journal admission: validation, the
//! rows it adds or the rows it removes, and the byte budget. `apply` then cannot fail.
use super::{
    change::{Change, Mutation},
    effect::Effect,
    evidence,
    experience::{session_key, Experience},
    graph::{growth_at_most, Row, RowKey},
    reads::check_clock,
    state::{Pool, State},
    EvidenceGuard, Result, StoreError,
};
use mfn_core::v2::{payload::PoolDescriptor, validate_pool_id, MemoryId, ReceiptIdentity};
use std::{collections::BTreeSet, time::Instant};

impl State {
    pub fn prepare(&self, effect: Effect, deadline: Instant) -> Result<Change> {
        validate_pool_id(effect.pool())?;
        let (mutation, next_bytes) = match &effect {
            Effect::PoolPut {
                pool_id,
                descriptor,
            } => self.pool_put(pool_id, descriptor)?,
            Effect::PoolDelete { pool_id } => self.pool_delete(pool_id),
            Effect::Experienced {
                pool_id,
                experience,
            } => self.experienced(pool_id, experience)?,
            Effect::Forget { pool_id, memory_id } => {
                self.forget_before(pool_id, *memory_id, u64::MAX, deadline)?
            }
            Effect::GuardedForget {
                pool_id,
                guard,
                receipt,
            } => self.guarded(pool_id, guard, *receipt, deadline)?,
            Effect::Row { .. } | Effect::Pointer { .. } => return Err(StoreError::InvalidRecord),
        };
        if Instant::now() >= deadline {
            return Err(StoreError::Deadline);
        }
        Ok(Change {
            name: effect.pool().to_owned(),
            effect,
            mutation,
            next_bytes,
        })
    }
}

pub(super) type Prepared = (Mutation, usize);

impl State {
    fn pool_put(&self, name: &str, descriptor: &PoolDescriptor) -> Result<Prepared> {
        descriptor.vector_space.validate()?;
        let old = self.pools.get(name);
        let held = old.map_or(0, |p| p.graph.known());
        if descriptor.capacity == 0 || held > descriptor.capacity {
            return Err(StoreError::Capacity);
        }
        if old.is_some_and(|p| p.descriptor.vector_space != descriptor.vector_space) {
            return Err(StoreError::Conflict);
        }
        let fresh = old
            .is_none()
            .then(|| Box::new(Pool::new(name, descriptor.clone())));
        let next = self.bytes + fresh.as_ref().map_or(0, |pool| pool.bytes());
        self.ensure(next)?;
        let descriptor = descriptor.clone();
        Ok((Mutation::PoolPut { descriptor, fresh }, next))
    }
}

impl State {
    fn pool_delete(&self, name: &str) -> Prepared {
        let held = self.pools.get(name).map_or(0, Pool::bytes);
        (Mutation::PoolDelete, self.bytes - held)
    }
}

impl State {
    fn experienced(&self, name: &str, experience: &Experience) -> Result<Prepared> {
        experience.validate()?;
        let pool = self.pools.get(name).ok_or(StoreError::PoolNotFound)?;
        let count = experience.arrived.len();
        fits(pool, experience)?;
        let session = session_key(&experience.session);
        let sequence = experience.receipt.sequence;
        if pool.graph.row((sequence, 0)).is_some() {
            return Err(StoreError::InvalidRecord);
        }
        let growth = growth_at_most(count, session.len(), !pool.graph.has_session(&session));
        let next = self.bytes.checked_add(growth).ok_or(StoreError::Capacity)?;
        self.ensure(next)?;
        let rows = (0..count)
            .map(|position| {
                let row = Row {
                    memory_id: experience.arrived[position],
                    session: session.clone(),
                    occurred_at_us: experience.occurred_at_us,
                    follows: experience.follows_at(position),
                    receipt: experience.receipt,
                };
                ((sequence, position as u8), row)
            })
            .collect();
        Ok((Mutation::Experienced { rows }, next))
    }
}

impl State {
    /// The rows of `memory` and the rows that follow it, from experiences admitted
    /// before the journal sequence `before`.
    pub(super) fn forget_before(
        &self,
        name: &str,
        memory: MemoryId,
        before: u64,
        deadline: Instant,
    ) -> Result<Prepared> {
        let Some(pool) = self.pools.get(name) else {
            return Ok((Mutation::Noop, self.bytes));
        };
        let rows = collect(pool.graph.rows_of(memory), before, deadline)?;
        let followers = collect(pool.graph.followers_of(memory), before, deadline)?;
        if rows.is_empty() && followers.is_empty() {
            return Ok((Mutation::Noop, self.bytes));
        }
        Ok((Mutation::Forget { rows, followers }, self.bytes))
    }
}

impl State {
    /// A guarded forget at its own journal position: the guard is compared with the
    /// memory's evidence before the forget's own sequence, which is the state every
    /// event ahead of it in the journal left. Equal, that evidence goes (nothing when
    /// it is empty); not equal, nothing changes (`Unmatched`), live and on replay.
    fn guarded(
        &self,
        name: &str,
        guard: &EvidenceGuard,
        receipt: ReceiptIdentity,
        deadline: Instant,
    ) -> Result<Prepared> {
        guard.validate()?;
        receipt.validate()?;
        if guard.store_generation != receipt.store_generation {
            return Err(StoreError::InvalidRecord);
        }
        let Some(pool) = self.pools.get(name) else {
            return Ok((Mutation::Noop, self.bytes));
        };
        let memory = guard.memory_id;
        let generation = guard.store_generation;
        let actual = evidence::inspect(pool, name, generation, memory, receipt.sequence, deadline)?;
        if &actual != guard {
            return Ok((Mutation::Unmatched, self.bytes));
        }
        self.forget_before(name, memory, receipt.sequence, deadline)
    }
}

/// Pool capacity bounds distinct memory IDs. Occurrence rows remain bounded by
/// the store byte budget, checked before applying or journalling an experience.
fn fits(pool: &Pool, experience: &Experience) -> Result<()> {
    let named = experience.arrived.iter().copied();
    let named: BTreeSet<MemoryId> = named
        .chain(experience.follows.map(|f| f.memory_id))
        .collect();
    let new = named
        .iter()
        .filter(|&&memory| !pool.graph.knows(memory))
        .count();
    let capacity = pool.descriptor.capacity;
    if pool.graph.known() + new > capacity {
        return Err(StoreError::Capacity);
    }
    Ok(())
}

fn collect(
    keys: impl Iterator<Item = RowKey>,
    before: u64,
    deadline: Instant,
) -> Result<Vec<RowKey>> {
    let mut collected = Vec::new();
    for (index, key) in keys.take_while(|key| key.0 < before).enumerate() {
        check_clock(index, deadline)?;
        collected.try_reserve(1).map_err(|_| StoreError::Capacity)?;
        collected.push(key);
    }
    Ok(collected)
}
