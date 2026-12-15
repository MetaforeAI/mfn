//! Context Prediction Engine v2: layer 4's mapping over layer 1's memories, which
//! memory follows which and when, by session and for the pool. No content is held.
pub mod v2;

pub use v2::{
    Activation, Active, ActiveCue, ContextActivate, CpeStore, ExperienceObserve, Fired,
    StoreConfig, StoreError, StoreStats, SubjectBinding, Successor,
};
