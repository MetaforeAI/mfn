//! One bounded scheduler per native owner; exclusion is engine-wide on disk.
use crate::v2::{PsrStore, StoreError};
use mfn_persistence::PersistenceError;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::JoinHandle};

pub(crate) fn start(
    store: Arc<PsrStore>,
    stop: watch::Receiver<bool>,
) -> JoinHandle<anyhow::Result<()>> {
    supervise(Arc::clone(&store), run(store, stop))
}

struct Guard {
    store: Arc<PsrStore>,
    clean: bool,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.store.snapshots.stopped();
        if !self.clean {
            self.store.snapshot_scheduler_failed();
        }
    }
}

pub(super) fn supervise(
    store: Arc<PsrStore>,
    work: impl std::future::Future<Output = anyhow::Result<()>> + Send + 'static,
) -> JoinHandle<anyhow::Result<()>> {
    store.snapshots.started();
    let mut guard = Guard {
        store,
        clean: false,
    };
    tokio::spawn(async move {
        let result = work.await;
        guard.clean = result.is_ok();
        // Move/drop the WHOLE guard in this future, not just a disjoint bool
        // capture that would drop the owner prematurely in the caller.
        drop(guard);
        result
    })
}

async fn run(store: Arc<PsrStore>, mut stop: watch::Receiver<bool>) -> anyhow::Result<()> {
    let mut ticks = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => return Ok(()),
            _ = ticks.tick() => {}
        }
        let check = Arc::clone(&store);
        let due = tokio::task::spawn_blocking(move || {
            check.checkpoint_due(mfn_core::current_timestamp())
        })
        .await??;
        if !due {
            continue;
        }
        let work = Arc::clone(&store);
        let result = tokio::task::spawn_blocking(move || work.checkpoint()).await?;
        if reportable(&result) {
            tracing::warn!("Canonical checkpoint failed; inspect health and storage");
        }
    }
}

fn reportable(result: &crate::v2::Result<mfn_persistence::Manifest>) -> bool {
    matches!(result, Err(error) if !matches!(error, StoreError::Persistence(PersistenceError::SnapshotBusy)))
}

pub(crate) async fn join(
    task: JoinHandle<anyhow::Result<()>>,
    deadline: Instant,
) -> anyhow::Result<()> {
    tokio::time::timeout_at(deadline.into(), task).await???;
    Ok(())
}
