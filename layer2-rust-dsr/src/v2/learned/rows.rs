//! The mappings in checkpoints and recovery.
//!
//! A checkpoint row is `[4] + pool + 0x00 + row key` holding `[2] + row
//! value` (row keys and values as `super::super::mapping::rows` writes them;
//! format byte 1 was written by the format that also kept records and is
//! refused as an older store). Recovery refuses a row of a pool that does not
//! exist, then installs a pool's header row first, then its other rows;
//! before the first journal event, and again at the end, every restored
//! mapping must hold exactly the rows its header declares. A journalled
//! learn replays by applying its rows; nothing is learned. Rows the
//! configured mapping cannot use (a header of another variant,
//! configuration or seed, a second header, a row before its header, a
//! malformed row, a broken count or invariant) hold the pool's mapping
//! instead (see `super::held`).
use super::effect::MappingEffect;
use super::held::{classify, Held};
use super::{Learned, PoolMapping};
use crate::v2::mapping::rows::HEADER_KEY;
use crate::v2::state::State;
use crate::v2::{Result, StoreError};
use mfn_core::v2::VectorMode;
use mfn_persistence::{checkpoint::CheckpointTxn, PersistenceError};
use std::sync::Arc;

pub(in crate::v2) const PREFIX: u8 = 4;
const FORMAT: u8 = 2;
/// The format byte of the store format that also kept records.
const OLDER_FORMAT: u8 = 1;

pub(in crate::v2) fn prefix(pool: &str) -> Vec<u8> {
    let mut key = vec![PREFIX];
    key.extend_from_slice(pool.as_bytes());
    key.push(0);
    key
}

fn key(pool: &str, row: &[u8]) -> Vec<u8> {
    let mut key = prefix(pool);
    key.extend_from_slice(row);
    key
}

/// Writes one learn's rows into a checkpoint candidate.
pub(in crate::v2) fn checkpoint(
    txn: &mut CheckpointTxn<'_>,
    pool: &str,
    effect: &MappingEffect,
) -> mfn_persistence::Result<()> {
    for row in &effect.rows {
        let mut value = Vec::with_capacity(1 + row.value.0.len());
        value.push(FORMAT);
        value.extend_from_slice(&row.value.0);
        txn.put(&key(pool, &row.key.0), &value)?;
    }
    for removed in &effect.deleted {
        txn.delete(&key(pool, &removed.0))?;
    }
    Ok(())
}

/// The pool and row key of a mapping checkpoint key.
fn split(key: &[u8]) -> Option<(&str, &[u8])> {
    let rest = key.strip_prefix(&[PREFIX])?;
    let end = rest.iter().position(|&byte| byte == 0)?;
    let pool = std::str::from_utf8(&rest[..end]).ok()?;
    Some((pool, &rest[end + 1..]))
}

/// One checkpoint row into the state being restored.
pub(in crate::v2) fn restore(
    state: &mut State,
    key: &[u8],
    value: &[u8],
) -> mfn_persistence::Result<()> {
    let (pool, row) = split(key).ok_or(PersistenceError::Corrupt("DSR mapping row key"))?;
    let value = match value.split_first() {
        Some((&FORMAT, value)) => value,
        Some((&OLDER_FORMAT, _)) => {
            return Err(PersistenceError::Corrupt(crate::v2::checkpoint::OLDER))
        }
        _ => return Err(PersistenceError::Corrupt("DSR mapping row format")),
    };
    state
        .restore_mapping_row(pool, row, value)
        .map_err(crate::v2::checkpoint::replay_error)
}

impl State {
    /// The empty mapping the configured setting gives this pool: the setup
    /// every row for it must match.
    fn template(&self, pool: &str) -> std::result::Result<Learned, Held> {
        let found = self.pools.get(pool).ok_or(Held::Unrestorable)?;
        let space = &found.descriptor.vector_space;
        if space.mode != VectorMode::Caller {
            return Err(Held::Unrestorable);
        }
        let fresh = Learned::fresh(self.mapping, pool, space.dimensions);
        fresh.map_err(|_| Held::Unrestorable)
    }

    /// One checkpoint row of an existing pool; a row the configured
    /// mapping cannot use holds the pool's mapping instead of failing.
    fn restore_mapping_row(&mut self, pool: &str, row: &[u8], value: &[u8]) -> Result<()> {
        let found = self.pools.get(pool).ok_or(StoreError::InvalidRecord)?;
        if found.held.is_some() {
            return Ok(());
        }
        if let Err(why) = self.install_checkpoint_row(pool, row, value) {
            self.hold(pool, why);
        }
        Ok(())
    }
}

impl State {
    fn install_checkpoint_row(
        &mut self,
        pool: &str,
        row: &[u8],
        value: &[u8],
    ) -> std::result::Result<(), Held> {
        if row == HEADER_KEY {
            return self.install_checkpoint_header(pool, value);
        }
        let (seen, _) = self.restoring.get_mut(pool).ok_or(Held::Unrestorable)?;
        *seen += 1;
        let found = self.pools.get_mut(pool).ok_or(Held::Unrestorable)?;
        let mapping = found.mapping.as_mut().ok_or(Held::Unrestorable)?;
        let learned = Arc::get_mut(&mut mapping.learned).ok_or(Held::Unrestorable)?;
        learned.put_row(row, value).map_err(|_| Held::Unrestorable)
    }

    fn install_checkpoint_header(
        &mut self,
        pool: &str,
        value: &[u8],
    ) -> std::result::Result<(), Held> {
        let template = self.template(pool)?;
        let blank = template
            .blank_from(value)
            .map_err(|error| classify(&template, value, error))?;
        let declared = blank.declared_rows(value).map_err(|_| Held::Unrestorable)?;
        let found = self.pools.get_mut(pool).ok_or(Held::Unrestorable)?;
        if found.mapping.is_some() || self.restoring.contains_key(pool) {
            return Err(Held::Unrestorable);
        }
        found.mapping = Some(PoolMapping::new(Arc::new(blank)));
        self.restoring.insert(pool.to_owned(), (1, declared));
        Ok(())
    }
}

impl State {
    /// Ends the checkpoint rows: each restored mapping holding exactly the
    /// rows its header declares is charged and installed, any other is
    /// held. Idempotent.
    pub(in crate::v2) fn finish_checkpoint_mappings(&mut self) -> Result<()> {
        if self.restoring.is_empty() {
            return Ok(());
        }
        let pools: Vec<String> = self.restoring.keys().cloned().collect();
        for pool in pools {
            let (seen, declared) = self.restoring[&pool];
            let found = self.pools.get(&pool).ok_or(StoreError::InvalidRecord)?;
            let held = found.mapping.as_ref().map(|m| m.learned.row_count());
            if seen != declared || held != Some(declared) {
                self.hold(&pool, Held::Unrestorable);
                continue;
            }
            self.restoring.remove(&pool);
            let found = self.pools.get_mut(&pool).ok_or(StoreError::InvalidRecord)?;
            let mapping = found.mapping.take().ok_or(StoreError::InvalidRecord)?;
            // Restored rows were never charged: the whole charge is new.
            let installed = PoolMapping::new(mapping.learned);
            let (next, pool_bytes) = self.mapping_bytes(&pool, 0, installed.charge)?;
            self.install_mapping(&pool, installed, next, pool_bytes);
        }
        Ok(())
    }

    /// After recovery: checkpoint rows finished, and every mapping whose
    /// cross-row invariants do not hold is held.
    pub(in crate::v2) fn finish_mapping_restore(&mut self) -> Result<()> {
        self.finish_checkpoint_mappings()?;
        let broken: Vec<String> = self
            .pools
            .iter()
            .filter(|(_, found)| {
                let mapping = found.mapping.as_ref();
                mapping.is_some_and(|mapping| mapping.learned.validate().is_err())
            })
            .map(|(name, _)| name.clone())
            .collect();
        for pool in broken {
            self.hold(&pool, Held::Unrestorable);
        }
        Ok(())
    }
}

impl State {
    /// Replays one journalled learn: its rows onto the pool's mapping, or
    /// onto an empty one of the configured setup for the pool's first. A
    /// learn the configured mapping cannot use holds the pool's mapping.
    pub(in crate::v2) fn replay_mapping(
        &mut self,
        pool: &str,
        effect: &MappingEffect,
    ) -> Result<()> {
        let found = self.pools.get(pool).ok_or(StoreError::InvalidRecord)?;
        if found.held.is_some() {
            return Ok(());
        }
        let old = self.mapping_charge(pool);
        let taken = self
            .pools
            .get_mut(pool)
            .and_then(|found| found.mapping.take());
        match self.replayed(pool, taken, effect) {
            Ok(learned) => {
                let installed = PoolMapping::new(Arc::new(learned));
                let (next, pool_bytes) = self.mapping_bytes(pool, old, installed.charge)?;
                self.install_mapping(pool, installed, next, pool_bytes);
            }
            Err(why) => self.hold_released(pool, why, old),
        }
        Ok(())
    }
}

impl State {
    fn replayed(
        &self,
        pool: &str,
        taken: Option<PoolMapping>,
        effect: &MappingEffect,
    ) -> std::result::Result<Learned, Held> {
        let delta = effect.delta();
        let header = delta.put.first().ok_or(Held::Unrestorable)?;
        if header.0 != HEADER_KEY {
            return Err(Held::Unrestorable);
        }
        let template = self.template(pool)?;
        let refused = |error| classify(&template, &header.1, error);
        let mut learned = match taken {
            Some(mapping) => Arc::unwrap_or_clone(mapping.learned),
            None => template.blank_from(&header.1).map_err(refused)?,
        };
        learned.apply(&delta).map_err(refused)?;
        Ok(learned)
    }
}

impl State {
    /// The charge of the pool's installed mapping (0 for none).
    pub(in crate::v2) fn mapping_charge(&self, pool: &str) -> usize {
        let found = self.pools.get(pool);
        found
            .and_then(|found| found.mapping.as_ref())
            .map_or(0, |mapping| mapping.charge)
    }

    /// The store's and the pool's charged bytes with the pool's mapping
    /// charged at `charge` instead of `old`.
    pub(in crate::v2) fn mapping_bytes(
        &self,
        pool: &str,
        old: usize,
        charge: usize,
    ) -> Result<(usize, usize)> {
        let found = self.pools.get(pool).ok_or(StoreError::PoolNotFound)?;
        let next = self.replacement(old, charge)?;
        Ok((next, found.bytes - old + charge))
    }

    /// Installs a prepared mapping; infallible and allocation-free. Returns
    /// the replaced mapping so the caller frees it outside the locks.
    pub(in crate::v2) fn install_mapping(
        &mut self,
        pool: &str,
        mapping: PoolMapping,
        next_bytes: usize,
        pool_bytes: usize,
    ) -> Option<PoolMapping> {
        let found = self.pools.get_mut(pool).expect("a prepared pool");
        found.bytes = pool_bytes;
        self.bytes = next_bytes;
        found.mapping.replace(mapping)
    }
}
