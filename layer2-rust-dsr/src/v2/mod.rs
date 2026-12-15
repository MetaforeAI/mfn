//! Canonical v2 layer 2: pools and their learned mappings, with committed
//! LMDB checkpoints, served over the native v2 socket.
mod budget;
mod change;
mod checkpoint;
mod dispatch;
mod effect;
mod error;
mod index;
mod intent;
mod learned;
pub mod mapping;
mod model;
mod mutations;
mod operational;
mod pools;
mod prepare;
pub(crate) mod runtime;
mod state;
mod store;

pub use dispatch::Dispatcher;
pub use error::{Result, StoreError};
pub use learned::{
    ActivateRequest, Activated, LearnEvent, LearnRequest, MappingStats, ResetRequest, WarmRequest,
    Warmed,
};
pub use model::{StoreConfig, StoreStats};
pub use operational::{ConnectionMetrics, SnapshotMetrics};
pub use runtime::NativeServer;
pub use store::DsrStore;

#[cfg(test)]
mod tests;
