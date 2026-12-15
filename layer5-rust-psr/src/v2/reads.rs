use super::{
    shape::{self, CompleteRequest, CompleteResponse},
    PsrStore, Result, StoreError, StoreStats,
};
use mfn_core::v2::{
    payload::{Page, PoolDescriptor},
    validate_pool_id,
};
use std::{collections::BinaryHeap, time::Instant};

impl PsrStore {
    pub fn stats(&self) -> StoreStats {
        self.state.read().stats()
    }
}

impl PsrStore {
    pub fn stats_until(&self, deadline: Instant) -> Result<StoreStats> {
        Ok(self.read_until(deadline)?.stats())
    }
}

impl PsrStore {
    pub fn pool_until(&self, name: &str, deadline: Instant) -> Result<Option<PoolDescriptor>> {
        validate_pool_id(name)?;
        Ok(self
            .read_until(deadline)?
            .pools
            .get(name)
            .map(|pool| pool.descriptor.clone()))
    }
}

impl PsrStore {
    pub fn pools_until(
        &self,
        page: &Page,
        deadline: Instant,
    ) -> Result<(Vec<String>, Option<String>)> {
        page.validate()?;
        let state = self.read_until(deadline)?;
        let mut heap = BinaryHeap::new();
        for (index, name) in state
            .pools
            .keys()
            .filter(|name| page.after.as_ref().is_none_or(|after| *name > after))
            .enumerate()
        {
            if index % 64 == 0 && Instant::now() >= deadline {
                return Err(StoreError::Deadline);
            }
            heap.push(name.clone());
            if heap.len() > page.top_k + 1 {
                heap.pop();
            }
        }
        let mut names = heap.into_sorted_vec();
        let more = names.len() > page.top_k;
        names.truncate(page.top_k);
        let next = more.then(|| names.last().cloned()).flatten();
        Ok((names, next))
    }
}

impl PsrStore {
    /// `internal.shape.complete`. A deadline answers nothing, never partial results.
    pub fn complete_until(
        &self,
        name: &str,
        request: &CompleteRequest,
        deadline: Instant,
    ) -> Result<CompleteResponse> {
        validate_pool_id(name)?;
        let graph = request.graph()?;
        let state = self.read_until(deadline)?;
        let pool = state.pools.get(name).ok_or(StoreError::PoolNotFound)?;
        let completions = shape::complete(
            &pool.table,
            &graph,
            request.context_count,
            request.candidate_count,
            request.top_k,
            deadline,
        )?;
        Ok(CompleteResponse {
            completions,
            patterns: pool.table.shapes(),
            observations: pool.observations,
        })
    }
}

impl PsrStore {
    pub(super) fn read_until(
        &self,
        deadline: Instant,
    ) -> Result<parking_lot::RwLockReadGuard<'_, super::state::State>> {
        self.state
            .try_read_until(deadline)
            .ok_or(StoreError::Deadline)
    }
}
