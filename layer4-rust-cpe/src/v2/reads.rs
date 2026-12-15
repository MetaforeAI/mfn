use super::{evidence, model::StoreStats, CpeStore, EvidenceGuard, Result, StoreError};
use mfn_core::v2::{
    payload::{Page, PoolDescriptor},
    validate_pool_id, MemoryId,
};
use std::{collections::BinaryHeap, time::Instant};

impl CpeStore {
    pub fn stats(&self) -> StoreStats {
        self.state.read().stats()
    }
    pub fn stats_until(&self, deadline: Instant) -> Result<StoreStats> {
        Ok(self.read_until(deadline)?.stats())
    }
    pub fn pool_until(&self, name: &str, deadline: Instant) -> Result<Option<PoolDescriptor>> {
        validate_pool_id(name)?;
        Ok(self
            .read_until(deadline)?
            .pools
            .get(name)
            .map(|pool| pool.descriptor.clone()))
    }
    pub fn pools_until(
        &self,
        page: &Page,
        deadline: Instant,
    ) -> Result<(Vec<String>, Option<String>)> {
        page.validate()?;
        let state = self.read_until(deadline)?;
        let mut heap = BinaryHeap::with_capacity(page.top_k + 1);
        for (index, name) in state.pools.keys().enumerate() {
            check_clock(index, deadline)?;
            if page.after.as_ref().is_some_and(|after| name <= after) {
                continue;
            }
            if heap.len() < page.top_k + 1 {
                heap.push(name.clone());
            } else if name < heap.peek().expect("nonempty heap") {
                *heap.peek_mut().expect("nonempty heap") = name.clone();
            }
        }
        let mut names = heap.into_sorted_vec();
        let more = names.len() > page.top_k;
        names.truncate(page.top_k);
        let cursor = more.then(|| names.last().expect("positive page").clone());
        Ok((names, cursor))
    }
}

impl CpeStore {
    /// `internal.context.inspect`: the guard of `id`'s evidence in the admitted state.
    pub fn inspect_evidence(
        &self,
        pool: &str,
        id: MemoryId,
        deadline: Instant,
    ) -> Result<EvidenceGuard> {
        validate_pool_id(pool)?;
        let state = self.read_until(deadline)?;
        let owner = state.pools.get(pool).ok_or(StoreError::PoolNotFound)?;
        evidence::inspect(owner, pool, self.generation, id, u64::MAX, deadline)
    }
}

impl CpeStore {
    pub(super) fn read_until(
        &self,
        deadline: Instant,
    ) -> Result<parking_lot::RwLockReadGuard<'_, super::state::State>> {
        if Instant::now() >= deadline {
            return Err(StoreError::Deadline);
        }
        self.state
            .try_read_until(deadline)
            .ok_or(StoreError::Deadline)
    }
}

pub(super) fn check_clock(index: usize, deadline: Instant) -> Result<()> {
    if index.is_multiple_of(64) && Instant::now() >= deadline {
        return Err(StoreError::Deadline);
    }
    Ok(())
}
