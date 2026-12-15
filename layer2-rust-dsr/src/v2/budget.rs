//! Conservative accounting of pools; a mapping charges its own rows (see
//! `learned`). An allocation charge, not a claim of exact allocator/RSS
//! measurement.
use mfn_core::v2::payload::PoolDescriptor;

pub(super) fn pool(name: &str, descriptor: &PoolDescriptor) -> usize {
    1024 + name.len() + descriptor.vector_space.id.capacity()
}
