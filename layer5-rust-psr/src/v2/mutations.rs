//! Admission: the mutation gate, the retry check by operation ID, then the
//! effect is built and prepared under the state lock and journalled; the
//! journal applies the change. A refused admission changes nothing.
use super::{
    effect::Effect,
    intent,
    shape::{self, ObserveRequest, ShapeError},
    state::State,
    PsrStore, Result, StoreError,
};
use mfn_core::v2::{
    payload::{Action, PoolPut},
    OperationId, Receipt,
};
use std::time::{Duration, Instant};

/// How far ahead of this owner's clock an observation's time may be.
const FUTURE_US: u64 = 300_000_000;

impl PsrStore {
    pub fn admit_pool_put(&self, name: &str, put: PoolPut, id: OperationId) -> Result<Receipt> {
        self.admit_action_until(name, Action::PoolPut(put), id, deadline())
    }
}

impl PsrStore {
    /// `pool.put` and `pool.delete`; every other action is refused.
    pub fn admit_action_until(
        &self,
        name: &str,
        action: Action,
        id: OperationId,
        deadline: Instant,
    ) -> Result<Receipt> {
        let intent = intent::action(name, &action)?;
        self.admit(id, &intent, deadline, |state| {
            let pool_id = name.to_owned();
            match action {
                Action::PoolPut(put) => Ok(Effect::PoolPut {
                    budget_bytes: state.pools.get(name).map_or(state.budget, |p| p.budget),
                    pool_id,
                    descriptor: put.resolve(5)?,
                }),
                Action::PoolDelete(_) => Ok(Effect::PoolDelete { pool_id }),
                _ => Err(StoreError::InvalidRecord),
            }
        })
    }
}

impl PsrStore {
    /// `internal.shape.observe`: counts pure structural Format-5 shapes,
    /// evicting uncounted shapes when the pool's budget would be passed.
    pub fn admit_observe_until(
        &self,
        name: &str,
        request: &ObserveRequest,
        id: OperationId,
        deadline: Instant,
    ) -> Result<Receipt> {
        mfn_core::v2::validate_pool_id(name)?;
        let graph = request.graph()?;
        let ahead = request
            .occurred_at_us
            .saturating_sub(mfn_core::current_timestamp());
        if ahead > FUTURE_US {
            return Err(ShapeError::Bounds("occurred_at_us").into());
        }
        let intent = intent::observe(name, request, &graph);
        self.admit(id, &intent, deadline, |state| {
            let pool = state.pools.get(name).ok_or(StoreError::PoolNotFound)?;
            let (evicted, dropped) =
                shape::plan(&pool.table, &graph, request.extends, pool.budget)?;
            Ok(Effect::ShapeObserve {
                pool_id: name.to_owned(),
                occurred_at_us: request.occurred_at_us,
                node_count: graph.node_count(),
                edges: graph.edges().to_vec(),
                extends: request.extends,
                evicted,
                dropped,
            })
        })
    }
}

impl PsrStore {
    fn admit(
        &self,
        id: OperationId,
        intent: &serde_json::Value,
        deadline: Instant,
        build: impl FnOnce(&State) -> Result<Effect>,
    ) -> Result<Receipt> {
        let gate = self
            .mutation
            .try_lock_until(deadline)
            .ok_or(StoreError::Deadline)?;
        if let Some(receipt) = self.journal.retry_until(id, intent, deadline)? {
            return Ok(receipt);
        }
        let mut state = self
            .state
            .try_write_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let effect = build(&state)?;
        let payload = effect.encode()?;
        let change = state.prepare(effect)?;
        let mut retired = None;
        let receipt = self
            .journal
            .admit_until(id, intent, payload, deadline, |_| {
                retired = Some(state.apply(change));
            })?;
        drop(state);
        drop(gate);
        drop(retired);
        Ok(receipt)
    }
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}
