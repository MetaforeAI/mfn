use super::{JournalConfig, PersistenceError, Result};
use mfn_core::v2::{OperationId, Receipt};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, VecDeque},
    sync::{Condvar, Mutex, MutexGuard, TryLockError},
    time::{Duration, Instant},
};
use tokio::sync::Notify;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub receipt: Receipt,
    pub hash: [u8; 32],
}
pub(crate) struct Queued {
    pub frame: Vec<u8>,
    pub receipt: Receipt,
}

pub(crate) struct State {
    pub queue: VecDeque<Queued>,
    pub ledger: HashMap<OperationId, Entry>,
    pub expirations: BinaryHeap<Reverse<(u64, OperationId)>>,
    pub bytes: usize,
    pub events: usize,
    pub next_sequence: u64,
    pub committed_sequence: u64,
    pub closing: bool,
    pub paused: bool,
    pub failed: bool,
    pub last_error: Option<String>,
    pub done: bool,
}

pub(crate) struct Shared {
    pub committed: std::sync::atomic::AtomicU64,
    pub failed: std::sync::atomic::AtomicBool,
    pub state: Mutex<State>,
    pub wake: Condvar,
    pub changed: Notify,
    pub config: JournalConfig,
}

impl Shared {
    pub fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state.lock().map_err(|_| PersistenceError::Poisoned)
    }

    pub fn try_lock(&self) -> Result<Option<MutexGuard<'_, State>>> {
        match self.state.try_lock() {
            Ok(guard) => Ok(Some(guard)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Poisoned(_)) => Err(PersistenceError::Poisoned),
        }
    }

    pub fn lock_until(&self, deadline: Instant) -> Result<MutexGuard<'_, State>> {
        lock_until(&self.state, deadline)
    }

    pub fn notify(&self) {
        self.wake.notify_all();
        self.changed.notify_waiters();
    }
}

pub(crate) fn check_deadline(deadline: Instant) -> Result<()> {
    if Instant::now() >= deadline {
        return Err(PersistenceError::Deadline);
    }
    Ok(())
}

impl State {
    pub fn expire_receipts(&mut self, now_us: u64) {
        while self
            .expirations
            .peek()
            .is_some_and(|entry| entry.0 .0 < now_us)
        {
            let Reverse((_, id)) = self.expirations.pop().unwrap();
            self.ledger.remove(&id);
        }
    }
}

pub(crate) fn lock_until<T>(lock: &Mutex<T>, deadline: Instant) -> Result<MutexGuard<'_, T>> {
    loop {
        check_deadline(deadline)?;
        match lock.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(_)) => return Err(PersistenceError::Poisoned),
            Err(TryLockError::WouldBlock) => {}
        }
        // Short admission sections contain no I/O. Storage callers also carry
        // deadlines, so a stalled writer cannot indefinitely block a new job.
        std::thread::sleep(
            Duration::from_micros(250).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}
