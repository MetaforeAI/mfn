use super::{
    files::Files,
    frame::write_group,
    state::{Queued, Shared, State},
    PersistenceError, Result,
};
use mfn_core::v2::ReceiptState;
use std::{
    sync::{Arc, MutexGuard},
    time::Instant,
};

pub(crate) fn run(files: Files, shared: &Arc<Shared>) {
    run_with_commit(files, shared, write_group);
}

pub(crate) fn run_with_commit<F>(files: Files, shared: &Arc<Shared>, mut commit: F)
where
    F: FnMut(&mut std::fs::File, &[Queued], u64) -> Result<()>,
{
    while let Ok(Some(batch)) = take_batch(shared) {
        let sequence = batch.last().unwrap().receipt.sequence;
        let result = commit_batch(&files, &batch, sequence, &mut commit);
        if !matches!(complete(shared, &batch, result, &files.failure), Ok(true)) {
            break;
        }
    }
    // CLOEXEC does not close descriptors during the fork-to-exec interval of
    // unrelated concurrent subprocesses. Explicitly unlock after all writer I/O
    // finishes so an inherited open-file description cannot fence a new owner.
    let unlocked = files.lock.unlock();
    finish(shared, unlocked);
    shared.notify();
    // Exclusive ownership outlives an unsuccessful shutdown deadline.
    drop(files.lock);
}

fn finish(shared: &Shared, unlocked: std::io::Result<()>) {
    if let Ok(mut state) = shared.state.lock() {
        if unlocked.is_err() {
            state.failed = true;
            state.last_error = Some("writer lock release failed".into());
            shared
                .failed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        state.done = true;
    }
}

fn take_batch(shared: &Shared) -> Result<Option<Vec<Queued>>> {
    let state = wait_for_work(shared)?;
    if state.queue.is_empty() {
        return Ok(None);
    }
    let mut state = wait_for_group(shared, state)?;
    let (mut batch, mut bytes) = (Vec::new(), 0);
    while !state.queue.is_empty()
        && batch.len() < shared.config.batch_events
        && bytes < shared.config.batch_bytes
    {
        let event = state.queue.pop_front().unwrap();
        bytes += event.frame.len();
        batch.push(event);
    }
    Ok(Some(batch))
}

fn wait_for_work(shared: &Shared) -> Result<MutexGuard<'_, State>> {
    let mut state = shared.lock()?;
    while state.queue.is_empty() && !state.closing {
        state = shared
            .wake
            .wait(state)
            .map_err(|_| PersistenceError::Poisoned)?;
    }
    Ok(state)
}

fn wait_for_group<'a>(
    shared: &'a Shared,
    mut state: MutexGuard<'a, State>,
) -> Result<MutexGuard<'a, State>> {
    let deadline = Instant::now() + shared.config.group_delay;
    while !state.closing
        && state.queue.len() < shared.config.batch_events
        && state.bytes < shared.config.batch_bytes
    {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let (guard, _) = shared
            .wake
            .wait_timeout(state, remaining)
            .map_err(|_| PersistenceError::Poisoned)?;
        state = guard;
    }
    Ok(state)
}

fn complete(
    shared: &Shared,
    batch: &[Queued],
    result: Result<()>,
    failure: &std::sync::atomic::AtomicBool,
) -> Result<bool> {
    let mut state = shared.lock()?;
    let result = result.and_then(|()| check_storage(failure));
    let success = result.is_ok();
    let abandoned = match result {
        Err(error) => {
            state.failed = true;
            shared
                .failed
                .store(true, std::sync::atomic::Ordering::Release);
            state.last_error = Some(error.to_string());
            state.bytes = 0;
            state.events = 0;
            Some(std::mem::take(&mut state.queue))
        }
        Ok(()) => {
            mark_committed(&mut state, batch);
            shared.committed.store(
                state.committed_sequence,
                std::sync::atomic::Ordering::Release,
            );
            None
        }
    };
    drop(state);
    shared.notify();
    drop(abandoned);
    Ok(success)
}

fn mark_committed(state: &mut State, batch: &[Queued]) {
    state.committed_sequence = batch.last().unwrap().receipt.sequence;
    for event in batch {
        if let Some(entry) = state.ledger.get_mut(&event.receipt.operation_id) {
            entry.receipt.state = ReceiptState::Committed;
        }
        state.bytes -= event.frame.len();
        state.events -= 1;
    }
}

fn commit_batch<F>(files: &Files, batch: &[Queued], sequence: u64, commit: &mut F) -> Result<()>
where
    F: FnMut(&mut std::fs::File, &[Queued], u64) -> Result<()>,
{
    let mut disk = files.disk.lock().map_err(|_| PersistenceError::Poisoned)?;
    if disk.failed {
        return Err(PersistenceError::WriterFailed);
    }
    check_storage(&disk.failure)?;
    commit(&mut disk.wal, batch, sequence)?;
    disk.sequence = sequence;
    check_storage(&disk.failure)?;
    if disk.wal.metadata()?.len() >= super::segments::ROTATE_BYTES {
        disk.seal()?;
    }
    check_storage(&disk.failure)?;
    Ok(())
}

fn check_storage(failure: &std::sync::atomic::AtomicBool) -> Result<()> {
    if failure.load(std::sync::atomic::Ordering::Acquire) {
        return Err(PersistenceError::WriterFailed);
    }
    Ok(())
}
