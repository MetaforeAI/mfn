//! Per-layer persistence. No central storage service, no disk I/O in admission.
//!
//! Callers validate/prepare fallible state changes before `Journal::admit`.
//! Its apply closure must be infallible and must not perform I/O. Calling admit
//! requires already owning the canonical mutation/state guards; callbacks must
//! never acquire another lock or perform I/O. Replay callbacks
//! must build private state: publish it only after open/recovery succeeds.
//! Explicitly call `shutdown`; Drop requests draining but cannot promise it.
mod admission;
pub mod checkpoint;
mod config;
mod control;
mod error;
mod files;
mod frame;
mod identity;
mod journal;
mod manifest;
mod metrics;
mod ownership;
mod recovery;
mod replay;
mod scan;
mod segments;
mod state;
mod wait;
mod worker;

pub use config::JournalConfig;
pub use control::CommitBoundary;
pub use error::{PersistenceError, Result};
pub use frame::Event;
pub use journal::Journal;
pub use manifest::{Manifest, ManifestBody, Segment, Snapshot, SnapshotFile};
pub use metrics::JournalMetrics;
pub use recovery::Recovery;
pub use replay::ReplayReport;

/// Validate/create a private owner directory, including trusted ancestors.
/// Native and embedded owners use the same no-symlink ownership contract.
pub fn ensure_private_directory(path: &std::path::Path) -> Result<()> {
    ownership::private_directory(path)
}

#[cfg(test)]
mod tests;
