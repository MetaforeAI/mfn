use super::{
    frame::{encode, Record},
    state::{check_deadline, Entry, Queued, State},
    Event, Journal, JournalConfig, PersistenceError, Result,
};
use mfn_core::v2::{
    canonical_intent_hash, OperationId, Receipt, ReceiptState, OPERATION_WINDOW_US,
};
use serde_json::Value;
use std::cmp::Reverse;
use std::time::{Duration, Instant};

impl Journal {
    /// Check retry identity before state-dependent preparation (e.g. a pool that
    /// was deleted after the original successful mutation). Intent must include
    /// operation name and pool/target, not just content. Admission rechecks it.
    pub fn retry(&self, id: OperationId, intent: &Value) -> Result<Option<Receipt>> {
        self.retry_until(id, intent, Instant::now() + Duration::from_secs(5))
    }

    pub fn retry_until(
        &self,
        id: OperationId,
        intent: &Value,
        deadline: Instant,
    ) -> Result<Option<Receipt>> {
        let now = mfn_core::current_timestamp();
        let (hash, _) = validate(id, intent, &serde_json::json!({}), now)?;
        let mut state = self.shared.lock_until(deadline)?;
        state.expire_receipts(now);
        check_deadline(deadline)?;
        self.retry_state(&state, id, &hash)
    }
}

impl Journal {
    /// Validate/prepare fallible state changes first. Apply is infallible, once,
    /// while retaining the already-acquired canonical guard; never acquire a
    /// new lock or perform I/O inside the journal callback.
    pub fn admit<F>(
        &self,
        id: OperationId,
        intent: &Value,
        payload: Value,
        apply: F,
    ) -> Result<Receipt>
    where
        F: FnOnce(&Receipt),
    {
        self.admit_until(
            id,
            intent,
            payload,
            Instant::now() + Duration::from_secs(5),
            apply,
        )
    }
}

impl Journal {
    /// Deadline applies through preparation and the final irreversible reserve.
    /// Once reserved, apply/enqueue and the writer complete regardless of time.
    pub fn admit_until<F>(
        &self,
        id: OperationId,
        intent: &Value,
        payload: Value,
        deadline: Instant,
        apply: F,
    ) -> Result<Receipt>
    where
        F: FnOnce(&Receipt),
    {
        self.admit_checked_until((id, None), intent, payload, deadline, apply)
    }
}

impl Journal {
    /// Prevent a prepared canonical origin being stored under a different event.
    pub fn admit_prepared_until<F>(
        &self,
        expected: mfn_core::v2::ReceiptIdentity,
        intent: &Value,
        payload: Value,
        deadline: Instant,
        apply: F,
    ) -> Result<Receipt>
    where
        F: FnOnce(&Receipt),
    {
        self.admit_checked_until(
            (expected.operation_id, Some(expected)),
            intent,
            payload,
            deadline,
            apply,
        )
    }
}

impl Journal {
    /// Prevent a prepared canonical origin being stored under a different event,
    /// using an already-computed MFN-CI2 canonical intent hash.
    pub fn admit_prepared_hash_until<F>(
        &self,
        expected: mfn_core::v2::ReceiptIdentity,
        hash: [u8; 32],
        payload: Value,
        deadline: Instant,
        apply: F,
    ) -> Result<Receipt>
    where
        F: FnOnce(&Receipt),
    {
        self.admit_hashed_until(
            (expected.operation_id, Some(expected)),
            hash,
            payload,
            deadline,
            apply,
        )
    }
}

impl Journal {
    fn admit_checked_until<F>(
        &self,
        identity: (OperationId, Option<mfn_core::v2::ReceiptIdentity>),
        intent: &Value,
        payload: Value,
        deadline: Instant,
        apply: F,
    ) -> Result<Receipt>
    where
        F: FnOnce(&Receipt),
    {
        let (hash, _) = validate(identity.0, intent, &payload, mfn_core::current_timestamp())?;
        self.admit_hashed_until(identity, hash, payload, deadline, apply)
    }
}

impl Journal {
    fn admit_hashed_until<F>(
        &self,
        identity: (OperationId, Option<mfn_core::v2::ReceiptIdentity>),
        hash: [u8; 32],
        payload: Value,
        deadline: Instant,
        apply: F,
    ) -> Result<Receipt>
    where
        F: FnOnce(&Receipt),
    {
        let (id, expected) = identity;
        let now = mfn_core::current_timestamp();
        let expiry = validate_effect(id, &payload, now)?;
        let mut state = self.shared.lock_until(deadline)?;
        state.expire_receipts(now);
        if let Some(receipt) = self.retry_state(&state, id, &hash)? {
            return Ok(receipt);
        }
        if self
            .storage_failed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(PersistenceError::WriterFailed);
        }
        check_admission(&state, &self.shared.config)?;
        let event = self.encode_event(id, state.next_sequence, hash, payload)?;
        super::identity::check_prepared(expected, &event.receipt)?;
        check_deadline(deadline)?;
        state.reserve(&event, hash, expiry, &self.shared.config, deadline)?;
        let receipt = event.receipt.clone();
        apply(&receipt);
        state.queue.push_back(event);
        drop(state);
        self.shared.wake.notify_one();
        Ok(receipt)
    }
}

impl Journal {
    fn encode_event(
        &self,
        id: OperationId,
        sequence: u64,
        hash: [u8; 32],
        payload: Value,
    ) -> Result<Queued> {
        let receipt = Receipt {
            store_generation: self.generation,
            writer_epoch: self.epoch,
            sequence,
            operation_id: id,
            state: ReceiptState::Accepted,
        };
        let frame = encode(&Record::Event(Event {
            receipt: receipt.clone(),
            intent_hash: hash,
            payload,
        }))?;
        Ok(Queued { frame, receipt })
    }
}

impl State {
    fn retry(&self, id: OperationId, hash: &[u8; 32]) -> Result<Option<Receipt>> {
        let Some(entry) = self.ledger.get(&id) else {
            return Ok(None);
        };
        if &entry.hash != hash {
            return Err(PersistenceError::Conflict);
        }
        let mut receipt = entry.receipt.clone();
        if self.failed && receipt.state == ReceiptState::Accepted {
            receipt.state = ReceiptState::Failed;
        }
        Ok(Some(receipt))
    }
}

impl State {
    fn reserve(
        &mut self,
        event: &Queued,
        hash: [u8; 32],
        expiry: u64,
        config: &JournalConfig,
        deadline: Instant,
    ) -> Result<()> {
        if event.frame.len() > config.max_bytes.saturating_sub(self.bytes) {
            return Err(PersistenceError::Capacity);
        }
        let next = self
            .next_sequence
            .checked_add(1)
            .ok_or(PersistenceError::Capacity)?;
        self.queue
            .try_reserve(1)
            .map_err(|_| PersistenceError::Capacity)?;
        self.ledger
            .try_reserve(1)
            .map_err(|_| PersistenceError::Capacity)?;
        self.expirations
            .try_reserve(1)
            .map_err(|_| PersistenceError::Capacity)?;
        check_deadline(deadline)?;
        let id = event.receipt.operation_id;
        id.validate_at(mfn_core::current_timestamp())?;
        self.ledger.insert(
            id,
            Entry {
                receipt: event.receipt.clone(),
                hash,
            },
        );
        self.expirations.push(Reverse((expiry, id)));
        self.next_sequence = next;
        self.bytes += event.frame.len();
        self.events += 1;
        Ok(())
    }
}

fn validate_effect(id: OperationId, effect: &Value, now: u64) -> Result<u64> {
    id.validate_at(now)?;
    if !effect.is_object() {
        return Err(PersistenceError::Config(
            "mutation intent/effect must be objects",
        ));
    }
    Ok(id.issued_at_us()?.saturating_add(OPERATION_WINDOW_US))
}

fn validate(id: OperationId, intent: &Value, effect: &Value, now: u64) -> Result<([u8; 32], u64)> {
    let expiry = validate_effect(id, effect, now)?;
    if !intent.is_object() {
        return Err(PersistenceError::Config(
            "mutation intent/effect must be objects",
        ));
    }
    let hash = canonical_intent_hash(intent)?;
    Ok((hash, expiry))
}

fn check_admission(state: &State, config: &JournalConfig) -> Result<()> {
    if state.failed {
        return Err(PersistenceError::WriterFailed);
    }
    if state.closing {
        return Err(PersistenceError::Closed);
    }
    if state.paused {
        return Err(PersistenceError::Paused);
    }
    if state.events >= config.max_events || state.ledger.len() >= config.max_receipts {
        return Err(PersistenceError::Capacity);
    }
    Ok(())
}

impl Journal {
    fn retry_state(
        &self,
        state: &State,
        id: OperationId,
        hash: &[u8; 32],
    ) -> Result<Option<Receipt>> {
        let mut receipt = state.retry(id, hash)?;
        if self
            .storage_failed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            if let Some(receipt) = &mut receipt {
                if receipt.state == ReceiptState::Accepted {
                    receipt.state = ReceiptState::Failed;
                }
            }
        }
        Ok(receipt)
    }
}
