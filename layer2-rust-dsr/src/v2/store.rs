use super::learned::held::refusal;
use super::{state::State, Result, StoreConfig, StoreError};
use mfn_core::v2::{DsrMappingMismatch, Receipt};
use mfn_persistence::{CommitBoundary, Journal, PersistenceError, Recovery};
use parking_lot::{Mutex, RwLock};
use std::{path::Path, time::Duration};
use std::{sync::Arc, time::Instant};

pub struct DsrStore {
    pub(super) journal: Arc<Journal>,
    pub(super) state: Arc<RwLock<State>>,
    pub(super) mutation: Arc<Mutex<()>>,
    pub(super) snapshots: std::sync::Arc<super::operational::SnapshotHealth>,
    pub(super) connections: super::operational::ConnectionHealth,
    pub(super) engine_root: std::path::PathBuf,
    /// `MFN_DSR_MAPPING`, fixed for the store's life.
    pub(super) mapping: mfn_core::v2::DsrMapping,
}

/// An open's refusal of a store an earlier format wrote, as its own error.
fn older_format(error: PersistenceError) -> StoreError {
    match error {
        PersistenceError::Corrupt(message) if message == super::checkpoint::OLDER => {
            StoreError::OlderFormat
        }
        error => error.into(),
    }
}

impl DsrStore {
    pub fn open(directory: &Path, mut config: StoreConfig) -> Result<(Self, Recovery)> {
        config.validate()?;
        if let Some(root) = &config.engine_root {
            mfn_persistence::ensure_private_directory(root)?;
        }
        config.journal.owner = "layer2".into();
        mfn_persistence::ensure_private_directory(directory)?;
        let mut state = State::new(config.max_canonical_bytes, config.mapping);
        let (mut journal, report) = Journal::open_state(directory, config.journal, |item| {
            super::checkpoint::restore(&mut state, item)
        })
        .map_err(older_format)?;
        state
            .finish_mapping_restore()
            .map_err(super::checkpoint::replay_error)?;
        let held = state.held();
        if !held.is_empty() && config.mapping_mismatch == DsrMappingMismatch::Refuse {
            journal.shutdown(Duration::from_secs(5))?;
            return Err(refusal(config.mapping, &held));
        }
        let snapshot_at = journal
            .latest_checkpoint()?
            .map_or(0, |snapshot| snapshot.created_at_us);
        let store = Self {
            journal: Arc::new(journal),
            state: Arc::new(RwLock::new(state)),
            mutation: Arc::new(Mutex::new(())),
            snapshots: std::sync::Arc::new(super::operational::SnapshotHealth::new(snapshot_at)),
            connections: Default::default(),
            engine_root: config.engine_root.unwrap_or_else(|| directory.to_owned()),
            mapping: config.mapping,
        };
        if !held.is_empty() {
            store.discard_held_at_open()?;
        }
        Ok((store, report))
    }
}

impl DsrStore {
    pub async fn await_commit(&self, receipt: &Receipt, timeout: Duration) -> Result<Receipt> {
        Ok(self.journal.await_commit(receipt, timeout).await?)
    }
    pub fn healthy(&self) -> bool {
        self.journal.healthy()
            && self.snapshot_metrics().healthy
            && self.connection_metrics().internal_failures == 0
    }
    pub fn shutdown(&mut self, timeout: Duration) -> Result<()> {
        let journal = Arc::get_mut(&mut self.journal).ok_or(StoreError::Deadline)?;
        Ok(journal.shutdown(timeout)?)
    }
}

impl DsrStore {
    /// Reconstruct for the layer's snapshot worker, never under a hot-state lock.
    /// This is not an LMDB snapshot publisher or a compaction operation.
    pub fn verify_committed_state(&self, boundary: CommitBoundary) -> Result<super::StoreStats> {
        let mut state = State::new(self.state.read().limit, self.mapping);
        self.journal
            .reconstruct(boundary, |item| {
                super::checkpoint::restore(&mut state, item)
            })
            .map_err(older_format)?;
        state
            .finish_mapping_restore()
            .map_err(super::checkpoint::replay_error)?;
        let held = state.held();
        if !held.is_empty() {
            return Err(refusal(self.mapping, &held));
        }
        Ok(state.stats())
    }
}

impl DsrStore {
    pub async fn flush(&self, timeout: Duration) -> Result<CommitBoundary> {
        Ok(self.journal.flush(timeout).await?)
    }
    pub fn pause_writes(&self) -> Result<()> {
        self.pause_writes_until(Instant::now() + Duration::from_secs(5))
    }
    pub fn resume_writes(&self) -> Result<()> {
        self.resume_writes_until(Instant::now() + Duration::from_secs(5))
    }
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
