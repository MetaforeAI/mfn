//! Reads of the pools layer 2 keeps: their descriptors, a page of their
//! names and the store's charge.
use super::{DsrStore, Result, StoreError, StoreStats};
use mfn_core::v2::{
    payload::{Page, PoolDescriptor},
    validate_pool_id,
};
use std::{collections::BinaryHeap, time::Instant};

impl DsrStore {
    pub fn stats(&self) -> StoreStats {
        self.state.read().stats()
    }

    pub fn stats_until(&self, deadline: Instant) -> Result<StoreStats> {
        Ok(self.read_until(deadline)?.stats())
    }

    pub fn pool(&self, name: &str) -> Result<Option<PoolDescriptor>> {
        self.pool_until(name, default_deadline())
    }

    pub fn pool_until(&self, name: &str, deadline: Instant) -> Result<Option<PoolDescriptor>> {
        validate_pool_id(name)?;
        Ok(self
            .read_until(deadline)?
            .pools
            .get(name)
            .map(|pool| pool.descriptor.clone()))
    }
}

impl DsrStore {
    pub fn pools(&self, page: &Page) -> Result<(Vec<String>, Option<String>)> {
        self.pools_until(page, default_deadline())
    }

    /// The first `top_k` pool names after `after`, ascending, and the cursor
    /// of the next page when there is one; the deadline is checked every 64
    /// pools.
    pub fn pools_until(
        &self,
        page: &Page,
        deadline: Instant,
    ) -> Result<(Vec<String>, Option<String>)> {
        page.validate()?;
        let state = self.read_until(deadline)?;
        let mut heap = BinaryHeap::new();
        let after = |name: &&String| page.after.as_ref().is_none_or(|after| *name > after);
        for (index, name) in state.pools.keys().filter(after).enumerate() {
            if index % 64 == 0 && Instant::now() >= deadline {
                return Err(StoreError::Deadline);
            }
            offer_name(&mut heap, name, page.top_k + 1);
        }
        let mut names = heap.into_sorted_vec();
        let more = names.len() > page.top_k;
        names.truncate(page.top_k);
        let next = names.last().cloned().filter(|_| more);
        Ok((names, next))
    }
}

impl DsrStore {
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

fn default_deadline() -> Instant {
    Instant::now() + std::time::Duration::from_millis(mfn_core::v2::DEFAULT_TIMEOUT_MS)
}

/// Keeps the `capacity` smallest names seen.
fn offer_name(heap: &mut BinaryHeap<String>, name: &str, capacity: usize) {
    if heap.len() < capacity {
        heap.push(name.to_owned());
        return;
    }
    if heap.peek().is_some_and(|worst| name < worst.as_str()) {
        heap.pop();
        heap.push(name.to_owned());
    }
}
