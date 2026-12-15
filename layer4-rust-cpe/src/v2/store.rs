use super::{state::State, Result, StoreConfig, StoreError};
use mfn_core::v2::Receipt;
use mfn_persistence::{CommitBoundary, Journal, Recovery};
use parking_lot::{Mutex, RwLock};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

pub struct CpeStore {
    pub(super) journal: Arc<Journal>,
    pub(super) state: Arc<RwLock<State>>,
    pub(super) mutation: Arc<Mutex<()>>,
    pub(super) generation: uuid::Uuid,
    pub(super) snapshots: Arc<super::operational::SnapshotHealth>,
    pub(super) connections: super::operational::ConnectionHealth,
    pub(super) engine_root: std::path::PathBuf,
}

impl CpeStore {
    pub fn open(directory: &Path, mut config: StoreConfig) -> Result<(Self, Recovery)> {
        config.validate()?;
        if let Some(root) = &config.engine_root {
            mfn_persistence::ensure_private_directory(root)?;
        }
        config.journal.owner = "layer4".into();
        mfn_persistence::ensure_private_directory(directory)?;
        let mut state = State::new(config.max_canonical_bytes)?;
        let (journal, report) = Journal::open_state(directory, config.journal, |item| {
            super::restore::restore(&mut state, item)
        })?;
        let generation = journal
            .next_identity_until(
                mfn_core::v2::OperationId::new(),
                Instant::now() + Duration::from_secs(30),
            )?
            .store_generation;
        let snapshot_at = journal
            .latest_checkpoint()?
            .map_or(0, |snapshot| snapshot.created_at_us);
        Ok((
            Self {
                journal: Arc::new(journal),
                state: Arc::new(RwLock::new(state)),
                mutation: Arc::new(Mutex::new(())),
                generation,
                snapshots: Arc::new(super::operational::SnapshotHealth::new(snapshot_at)),
                connections: Default::default(),
                engine_root: config.engine_root.unwrap_or_else(|| directory.to_owned()),
            },
            report,
        ))
    }
}

impl CpeStore {
    pub async fn await_commit(&self, receipt: &Receipt, timeout: Duration) -> Result<Receipt> {
        Ok(self.journal.await_commit(receipt, timeout).await?)
    }
    pub fn healthy(&self) -> bool {
        self.journal.healthy()
            && self.snapshot_metrics().healthy
            && self.connection_metrics().internal_failures == 0
    }
    pub fn shutdown(&mut self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        let pause = self.pause_writes_until(deadline);
        let journal = Arc::get_mut(&mut self.journal).ok_or(StoreError::Deadline)?;
        let stop = journal.shutdown(deadline.saturating_duration_since(Instant::now()));
        pause?;
        Ok(stop?)
    }
    pub async fn flush(&self, timeout: Duration) -> Result<CommitBoundary> {
        Ok(self.journal.flush(timeout).await?)
    }
    pub fn pause_writes(&self) -> Result<()> {
        self.pause_writes_until(Instant::now() + Duration::from_secs(5))
    }
}

impl CpeStore {
    pub fn pause_writes_until(&self, deadline: Instant) -> Result<()> {
        let _gate = self
            .mutation
            .try_lock_until(deadline)
            .ok_or(StoreError::Deadline)?;
        Ok(self.journal.pause_writes_until(deadline)?)
    }
    pub fn resume_writes_until(&self, deadline: Instant) -> Result<()> {
        let _gate = self
            .mutation
            .try_lock_until(deadline)
            .ok_or(StoreError::Deadline)?;
        Ok(self.journal.resume_writes_until(deadline)?)
    }
}
