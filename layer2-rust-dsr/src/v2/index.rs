//! Prepare a grown pool table privately; a failed admission leaves no spare
//! capacity in the canonical table. The table's buckets stay charged.
use super::{state::Pool, Result, StoreError};
use std::{collections::HashMap, mem::size_of};

#[derive(Default)]
pub(super) enum Index {
    #[default]
    Unchanged,
    Pools(HashMap<String, Pool>),
}

pub(super) fn charge<K, V>(map: &HashMap<K, V>) -> usize {
    if map.capacity() == 0 {
        return 0;
    }
    // Fresh std HashMaps use power-of-two buckets at <=7/8 occupancy. Call only
    // for a fresh prepared allocation; retain that charge across tombstones.
    let buckets = map
        .capacity()
        .saturating_mul(8)
        .div_ceil(7)
        .checked_next_power_of_two()
        .unwrap_or(usize::MAX);
    buckets
        .saturating_mul(size_of::<(K, V)>().saturating_add(1))
        .saturating_add(16 + 2 * std::mem::align_of::<(K, V)>())
}

impl Index {
    /// A larger table when adding a pool would grow the current one.
    pub fn pools(
        map: &HashMap<String, Pool>,
        fresh: bool,
        current: usize,
    ) -> Result<(Self, usize)> {
        if !fresh || map.len() < map.capacity() {
            return Ok((Self::Unchanged, current));
        }
        let mut prepared = HashMap::new();
        let wanted = map.len().checked_add(1).ok_or(StoreError::Capacity)?;
        prepared
            .try_reserve(wanted)
            .map_err(|_| StoreError::Capacity)?;
        let next = charge(&prepared);
        Ok((Self::Pools(prepared), next))
    }
}
