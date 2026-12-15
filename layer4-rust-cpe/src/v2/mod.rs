//! Layer 4's canonical v2 owner: which of layer 1's memories follow which, and when.
//! It holds memory IDs, sessions, times and journal sequences; never a memory's
//! content, a label or an embedding.
mod activation;
mod activation_score;
mod change;
mod checkpoint;
mod checkpoint_forget;
mod checkpoint_keys;
mod context;
mod dispatch;
mod effect;
mod error;
mod evidence;
mod experience;
mod graph;
mod model;
mod mutations;
mod operational;
mod path;
mod prefix;
mod prepare;
mod reads;
mod restore;
pub(crate) mod runtime;
mod state;
mod store;

pub use activation::{Activation, Active, ActiveCue, ContextActivate, Successor};
pub use dispatch::Dispatcher;
pub use error::{Result, StoreError};
pub use evidence::{EvidenceGuard, ForgetEvidence};
pub use experience::{ExperienceObserve, Fired, SubjectBinding};
pub use model::{StoreConfig, StoreStats};
pub use path::{ContextPath, Path, PathEntry};
pub use runtime::{run_native, NativeServer};
pub use store::CpeStore;

#[cfg(test)]
mod tests;
