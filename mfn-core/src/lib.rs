//! Shared MFN 2.0 domain contracts and clock.
//! Layer 1 owns memory records; the coordinator owns workflows.
mod clock;
pub mod v2;

pub use clock::current_timestamp;

/// Current shared contract package version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
