use super::{effect::Effect, intent, state::State, DsrStore, Result, StoreError};
use mfn_core::v2::{
    payload::{Action, Empty, PoolPut},
    OperationId, Receipt,
};
use std::time::{Duration, Instant};

impl DsrStore {
    /// Admission only. Caller must inspect/await the returned durability receipt.
    pub fn admit_pool_put(&self, name: &str, put: PoolPut, id: OperationId) -> Result<Receipt> {
        self.admit_action_until(name, Action::PoolPut(put), id, default_deadline())
    }

    pub fn admit_pool_delete(&self, name: &str, id: OperationId) -> Result<Receipt> {
        self.admit_action_until(name, Action::PoolDelete(Empty {}), id, default_deadline())
    }
}

impl DsrStore {
    /// `pool.put` and `pool.delete`, the only public mutations layer 2
    /// serves. Every lock and the final journal reservation share one
    /// absolute deadline. The state guard is acquired before admission;
    /// apply cannot block on it after a receipt has been allocated. No disk
    /// I/O occurs under either lock.
    pub fn admit_action_until(
        &self,
        name: &str,
        action: Action,
        id: OperationId,
        deadline: Instant,
    ) -> Result<Receipt> {
        let gate = self
            .mutation
            .try_lock_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let intent = intent::action(name, &action)?;
        if let Some(receipt) = self.journal.retry_until(id, &intent, deadline)? {
            return Ok(receipt);
        }
        let mut state = self
            .state
            .try_write_until(deadline)
            .ok_or(StoreError::Deadline)?;
        let effect = State::prepare_effect(name, action)?;
        let change = state.prepare(effect)?;
        let payload = change.effect().encode()?;
        let mut retired = None;
        let receipt = self
            .journal
            .admit_until(id, &intent, payload, deadline, |_| {
                retired = Some(state.apply(change));
            })?;
        drop(state);
        drop(gate);
        // A replaced pool table or a deleted pool is freed outside the locks.
        drop(retired);
        Ok(receipt)
    }
}

impl State {
    fn prepare_effect(name: &str, action: Action) -> Result<Effect> {
        let pool_id = name.to_owned();
        match action {
            Action::PoolPut(put) => Ok(Effect::PoolPut {
                pool_id,
                descriptor: put.resolve(2)?,
            }),
            Action::PoolDelete(_) => Ok(Effect::PoolDelete { pool_id }),
            _ => Err(StoreError::InvalidRecord),
        }
    }
}

fn default_deadline() -> Instant {
    Instant::now() + Duration::from_millis(mfn_core::v2::DEFAULT_TIMEOUT_MS)
}
