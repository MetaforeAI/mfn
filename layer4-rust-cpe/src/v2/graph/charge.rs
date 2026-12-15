//! Conservative byte charges for the derived B-tree indexes, from the real types.
use std::mem::size_of;

/// A std B-tree node holds at most eleven entries and, below the root, at least five.
const SLOTS: usize = 11;
const MINIMUM_FILL: usize = 5;
const NODE_HEADER: usize = 16;

/// One node of a `BTreeMap<K, V>` (a set is a map to a zero-sized value), counted
/// as an internal node with its twelve child edges.
const fn node<K, V>() -> usize {
    NODE_HEADER + SLOTS * (size_of::<K>() + size_of::<V>()) + (SLOTS + 1) * size_of::<usize>()
}

/// Upper bound per entry: every node internal and at its minimum fill.
pub(super) const fn entry<K, V>() -> usize {
    node::<K, V>().div_ceil(MINIMUM_FILL)
}

/// The root node a map holds once it has an entry, whatever its fill.
pub(super) const fn root<K, V>() -> usize {
    node::<K, V>()
}
