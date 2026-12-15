use super::{PsrStore, Result};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub(super) struct SnapshotHealth {
    healthy: AtomicBool,
    failures: AtomicU64,
    last_success: AtomicU64,
    running: AtomicBool,
    scheduler_failed: AtomicBool,
}

#[derive(Serialize)]
pub struct SnapshotMetrics {
    pub healthy: bool,
    pub failures: u64,
    pub last_published_capture_us: u64,
    pub scheduler_running: bool,
    pub scheduler_failed: bool,
}

impl SnapshotHealth {
    pub(super) fn new(captured_at: u64) -> Self {
        Self {
            healthy: AtomicBool::new(true),
            failures: AtomicU64::new(0),
            last_success: AtomicU64::new(captured_at),
            running: AtomicBool::new(false),
            scheduler_failed: AtomicBool::new(false),
        }
    }
}

impl SnapshotHealth {
    pub(super) fn record(&self, result: &mfn_persistence::Result<mfn_persistence::Manifest>) {
        match result {
            Ok(manifest) => {
                let at = manifest
                    .body
                    .snapshot
                    .as_ref()
                    .map_or(0, |s| s.created_at_us);
                self.last_success.store(at, Ordering::Relaxed);
                self.healthy.store(true, Ordering::Release);
            }
            Err(
                mfn_persistence::PersistenceError::SnapshotBusy
                | mfn_persistence::PersistenceError::Deadline,
            ) => {}
            Err(_) => {
                self.failures.fetch_add(1, Ordering::Relaxed);
                self.healthy.store(false, Ordering::Release);
            }
        }
    }
}

impl SnapshotHealth {
    pub(super) fn metrics(&self) -> SnapshotMetrics {
        SnapshotMetrics {
            healthy: self.healthy.load(Ordering::Acquire)
                && !self.scheduler_failed.load(Ordering::Acquire),
            failures: self.failures.load(Ordering::Relaxed),
            last_published_capture_us: self.last_success.load(Ordering::Relaxed),
            scheduler_running: self.running.load(Ordering::Acquire),
            scheduler_failed: self.scheduler_failed.load(Ordering::Acquire),
        }
    }
}

impl SnapshotHealth {
    pub(super) fn started(&self) {
        self.running.store(true, Ordering::Release);
    }
}

impl SnapshotHealth {
    pub(super) fn stopped(&self) {
        self.running.store(false, Ordering::Release);
    }
}

impl PsrStore {
    pub fn snapshot_metrics(&self) -> SnapshotMetrics {
        self.snapshots.metrics()
    }
}

impl PsrStore {
    pub(crate) fn snapshot_scheduler_failed(&self) {
        if !self.snapshots.scheduler_failed.swap(true, Ordering::AcqRel) {
            self.snapshots.failures.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl PsrStore {
    pub fn journal_metrics(&self) -> Result<mfn_persistence::JournalMetrics> {
        Ok(self.journal.metrics()?)
    }
}

#[derive(Default)]
pub(super) struct ConnectionHealth {
    peers: AtomicU64,
    internal: AtomicU64,
}

#[derive(Serialize)]
pub struct ConnectionMetrics {
    pub peer_disconnects: u64,
    pub internal_failures: u64,
}

impl PsrStore {
    pub fn connection_metrics(&self) -> ConnectionMetrics {
        ConnectionMetrics {
            peer_disconnects: self.connections.peers.load(Ordering::Relaxed),
            internal_failures: self.connections.internal.load(Ordering::Acquire),
        }
    }
}

impl PsrStore {
    pub(super) fn connection_failed(&self, internal: bool) {
        let counter = if internal {
            &self.connections.internal
        } else {
            &self.connections.peers
        };
        counter.fetch_add(1, Ordering::AcqRel);
    }
}
