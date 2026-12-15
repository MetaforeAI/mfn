use super::{
    change::Mutation,
    effect::Effect,
    experience::{Experience, ExperienceObserve, Follow, OPERATION},
    state::State,
    CpeStore, ForgetEvidence, Result, StoreError,
};
use mfn_core::v2::{
    payload::{layer_intent, Action, Empty, MemoryRef, PoolPut},
    MemoryId, OperationId, Receipt, ReceiptIdentity,
};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

impl CpeStore {
    pub fn admit_pool_put(&self, name: &str, put: PoolPut, id: OperationId) -> Result<Receipt> {
        self.admit_action_until(name, Action::PoolPut(put), id, default_deadline())
    }
    pub fn admit_pool_delete(&self, name: &str, id: OperationId) -> Result<Receipt> {
        self.admit_action_until(name, Action::PoolDelete(Empty {}), id, default_deadline())
    }
    pub fn admit_memory_delete(
        &self,
        name: &str,
        memory_id: MemoryId,
        id: OperationId,
    ) -> Result<Receipt> {
        self.admit_action_until(
            name,
            Action::MemoryDelete(MemoryRef { memory_id }),
            id,
            default_deadline(),
        )
    }
}

impl CpeStore {
    /// Retry lookup precedes state-dependent preparation. The immutable origin
    /// and infallible apply remain under one mutation/state gate through admit.
    pub fn admit_action_until(
        &self,
        name: &str,
        action: Action,
        id: OperationId,
        deadline: Instant,
    ) -> Result<Receipt> {
        mfn_core::v2::validate_pool_id(name)?;
        action.validate()?;
        let intent = layer_intent(operation(&action)?, Some(name), &action, 4)?;
        let pool_id = name.to_owned();
        self.admit(id, &intent, deadline, |_, _| match action {
            Action::PoolPut(put) => Ok(Effect::PoolPut {
                pool_id,
                descriptor: put.resolve(4)?,
            }),
            Action::PoolDelete(_) => Ok(Effect::PoolDelete { pool_id }),
            Action::MemoryDelete(reference) => Ok(Effect::Forget {
                pool_id,
                memory_id: reference.memory_id,
            }),
            _ => Err(StoreError::InvalidRecord),
        })
    }
}

impl CpeStore {
    /// `internal.experience.observe`: idempotent by operation ID. A retry with the
    /// same payload returns the original receipt and applies nothing again.
    pub fn admit_experience(
        &self,
        name: &str,
        observe: &ExperienceObserve,
        id: OperationId,
        deadline: Instant,
    ) -> Result<Receipt> {
        mfn_core::v2::validate_pool_id(name)?;
        observe.validate(mfn_core::current_timestamp())?;
        let intent = json!({"operation": OPERATION, "pool_id": name, "payload": observe});
        self.admit(id, &intent, deadline, |state, origin| {
            let pool = state.pools.get(name).ok_or(StoreError::PoolNotFound)?;
            let follows = observe.previous.last().map(|&memory_id| Follow {
                memory_id,
                interval_us: pool
                    .graph
                    .time_in(&super::experience::session_key(&observe.session), memory_id)
                    .and_then(|time| observe.occurred_at_us.checked_sub(time)),
            });
            let experience = Experience {
                session: observe.session.clone(),
                occurred_at_us: observe.occurred_at_us,
                arrived: observe.arrived.clone(),
                follows,
                receipt: origin,
            };
            Ok(Effect::Experienced {
                pool_id: name.to_owned(),
                experience: Arc::new(experience),
            })
        })
    }
}

impl CpeStore {
    /// `internal.context.forget`: admitted only when the guard equals the memory's
    /// evidence at the forget's own journal position, and applied there, at
    /// admission, like every other mutation. A stale or forged guard is refused with
    /// `EvidenceChanged` and nothing is journalled.
    pub fn admit_forget_evidence(
        &self,
        name: &str,
        request: ForgetEvidence,
        id: OperationId,
        deadline: Instant,
    ) -> Result<Receipt> {
        mfn_core::v2::validate_pool_id(name)?;
        request.validate()?;
        let intent =
            json!({"operation": "internal.context.forget", "pool_id": name, "payload": &request});
        self.admit(id, &intent, deadline, |state, origin| {
            state.pools.get(name).ok_or(StoreError::PoolNotFound)?;
            Ok(Effect::GuardedForget {
                pool_id: name.to_owned(),
                guard: request.guard,
                receipt: origin,
            })
        })
    }
}

impl CpeStore {
    fn admit<F>(
        &self,
        id: OperationId,
        intent: &serde_json::Value,
        deadline: Instant,
        effect: F,
    ) -> Result<Receipt>
    where
        F: FnOnce(&State, ReceiptIdentity) -> Result<Effect>,
    {
        let gate = self
            .mutation
            .try_lock_until(deadline)
            .ok_or(StoreError::Deadline)?;
        if let Some(receipt) = self.journal.retry_until(id, intent, deadline)? {
            return Ok(receipt);
        }
        let origin = self.journal.next_identity_until(id, deadline)?;
        let mut state = self
            .state
            .try_write_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let effect = effect(&state, origin)?;
        let change = state.prepare(effect, deadline)?;
        if matches!(change.mutation, Mutation::Unmatched) {
            return Err(StoreError::EvidenceChanged);
        }
        let payload = change.effect.encode()?;
        let mut retired = None;
        let receipt =
            self.journal
                .admit_prepared_until(origin, intent, payload, deadline, |_| {
                    retired = state.apply(change);
                })?;
        drop(state);
        drop(gate);
        drop(retired);
        Ok(receipt)
    }
}

fn operation(action: &Action) -> Result<&'static str> {
    match action {
        Action::PoolPut(_) => Ok("pool.put"),
        Action::PoolDelete(_) => Ok("pool.delete"),
        Action::MemoryDelete(_) => Ok("memory.delete"),
        _ => Err(StoreError::InvalidRecord),
    }
}

pub(super) fn default_deadline() -> Instant {
    Instant::now() + Duration::from_millis(mfn_core::v2::DEFAULT_TIMEOUT_MS)
}
