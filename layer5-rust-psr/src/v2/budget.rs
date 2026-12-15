//! Allocation charges, not measured RSS. A pool reserves its whole shape
//! budget when created, so observations never meet the canonical bound;
//! within the budget each context and stored shape carries a fixed charge
//! (`shape::{CONTEXT_BYTES, SHAPE_BYTES}`).
use super::shape::MAX_OBSERVE_BYTES;
use mfn_core::v2::payload::PoolDescriptor;

/// Default per-pool shape budget (4 MiB), allowing 250+ pools within 1 GiB.
pub const DEFAULT_POOL_BUDGET: usize = 4 * 1024 * 1024;
/// A budget always holds one worst-case observation twice over, so evicting
/// uncounted shapes always makes room.
pub const MIN_POOL_BUDGET: usize = 2 * MAX_OBSERVE_BYTES;
/// Bounds one observation's eviction list well inside a journal frame.
pub const MAX_POOL_BUDGET: usize = 64 * 1024 * 1024;
/// The store's own fixed charge.
pub const STORE_BYTES: usize = 1024;

pub fn valid_budget(budget: usize) -> bool {
    (MIN_POOL_BUDGET..=MAX_POOL_BUDGET).contains(&budget)
}

/// What a pool reserves against the canonical bound.
pub fn pool(name: &str, descriptor: &PoolDescriptor, budget: usize) -> usize {
    1024 + name.len() + descriptor.vector_space.id.capacity() + budget
}
