use super::{change::Change, effect::Effect, Result, StoreError, StoreStats};
use mfn_core::v2::{payload::PoolDescriptor, DsrMapping};
use std::collections::HashMap;

/// One pool: its descriptor and its learned mapping. Nothing per memory.
pub(super) struct Pool {
    pub descriptor: PoolDescriptor,
    pub bytes: usize,
    /// Layer 2's learned mapping for this pool; its charge is in `bytes`.
    pub mapping: Option<super::learned::PoolMapping>,
    /// Why stored mapping rows of this pool are not in use (never with
    /// `mapping`); `None` when there are none or they are installed.
    pub held: Option<super::learned::held::Held>,
    /// How many times the pool's learned state was discarded: the high half
    /// of every unit id the pool's mapping answers, so no id is ever given to
    /// a unit of a later mapping of the same pool.
    pub generation: u32,
}

pub(super) struct State {
    pub pools: HashMap<String, Pool>,
    pub bytes: usize,
    pub limit: usize,
    pub pool_index_bytes: usize,
    /// The configured mapping: the one replay may install rows of.
    pub mapping: DsrMapping,
    /// Mappings whose checkpoint rows are being restored: (rows seen, rows
    /// the header declares). Empty outside recovery.
    pub restoring: std::collections::BTreeMap<String, (usize, usize)>,
    /// Pool mappings this process discarded that held learned state.
    pub discarded: u64,
}

impl State {
    pub fn new(limit: usize, mapping: DsrMapping) -> Self {
        Self {
            pools: HashMap::new(),
            bytes: 1024,
            limit,
            pool_index_bytes: 0,
            mapping,
            restoring: std::collections::BTreeMap::new(),
            discarded: 0,
        }
    }

    pub fn stats(&self) -> StoreStats {
        StoreStats {
            pools: self.pools.len(),
            charged_bytes: self.bytes,
            maximum_bytes: self.limit,
        }
    }

    /// The store's charge with `old` bytes replaced by `new`, refused past
    /// the limit.
    pub fn replacement(&self, old: usize, new: usize) -> Result<usize> {
        let next = self
            .bytes
            .checked_sub(old)
            .and_then(|value| value.checked_add(new))
            .ok_or(StoreError::Capacity)?;
        if next > self.limit {
            return Err(StoreError::Capacity);
        }
        Ok(next)
    }
}

impl State {
    pub fn replay(&mut self, effect: Effect) -> Result<()> {
        match &effect {
            Effect::MappingLearn { pool_id, learn } => return self.replay_mapping(pool_id, learn),
            Effect::MappingDiscard { pool_id } => return self.replay_discard(pool_id),
            _ => {}
        }
        let change: Change = self.prepare(effect)?;
        self.apply(change);
        Ok(())
    }
}
