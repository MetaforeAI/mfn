//! A pool's Format-5 structural shape table:
//! `ContextSig -> ContextEntry { total_observations, shapes: AttachSig -> ShapeStats }`.
use super::{AttachSig, ContextSig, Increment, ShapeError, ShapeKey, MAX_OBSERVE_SHAPES};
use std::{
    collections::{HashMap, HashSet},
    mem::size_of,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapeStats {
    pub support: u64,
    pub last_seen_us: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ContextEntry {
    pub total_observations: u64,
    pub shapes: HashMap<AttachSig, ShapeStats>,
}

#[derive(Debug, Default)]
pub struct Table {
    pub(super) contexts: HashMap<ContextSig, ContextEntry>,
    pub(super) shapes: usize,
    pub(super) bytes: usize,
}

/// Charge per stored shape entry: twice its map slot size for load factor.
pub const SHAPE_BYTES: usize = 2 * (size_of::<(AttachSig, ShapeStats)>() + 1);
/// Charge per stored context entry: twice its map slot size for load factor.
pub const CONTEXT_BYTES: usize = 2 * (size_of::<(ContextSig, ContextEntry)>() + 1);
/// Worst-case charge one observation can add (all 32 increments on fresh contexts).
pub const MAX_OBSERVE_BYTES: usize = MAX_OBSERVE_SHAPES * (CONTEXT_BYTES + SHAPE_BYTES);

/// An observation's validated, pre-allocated mutations against a `Table`.
#[derive(Debug)]
pub struct Prepared {
    pub(super) increments: Vec<Increment>,
    pub(super) victims: Vec<ShapeKey>,
    pub(super) dropped: Vec<ContextSig>,
    pub(super) fresh: HashMap<ContextSig, ContextEntry>,
    pub(super) bytes: usize,
    pub(super) shapes: usize,
}

impl Table {
    pub fn shapes(&self) -> usize {
        self.shapes
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn entry(&self, context: &ContextSig) -> Option<&ContextEntry> {
        self.contexts.get(context)
    }

    pub fn lookup(&self, context: &ContextSig, attach: &AttachSig) -> Option<(u64, u64)> {
        let entry = self.contexts.get(context)?;
        let stats = entry.shapes.get(attach)?;
        Some((stats.support, entry.total_observations))
    }

    pub(super) fn contains(&self, key: &ShapeKey) -> bool {
        self.contexts
            .get(&key.context)
            .is_some_and(|entry| entry.shapes.contains_key(&key.attach))
    }
}

impl Table {
    /// Bytes the increments add: new contexts plus new shapes.
    pub fn growth(&self, increments: &[Increment]) -> usize {
        let mut fresh = HashSet::new();
        increments
            .iter()
            .map(|inc| {
                let new_ctx =
                    !self.contexts.contains_key(&inc.key.context) && fresh.insert(inc.key.context);
                let ctx_bytes = if new_ctx { CONTEXT_BYTES } else { 0 };
                let shape_bytes = if self.contains(&inc.key) {
                    0
                } else {
                    SHAPE_BYTES
                };
                ctx_bytes + shape_bytes
            })
            .sum()
    }
}

impl Table {
    /// The contexts emptied by `victims` (and not fed by `increments`), in order.
    ///
    /// # Errors
    /// `InvalidEviction` if any victim is missing, repeated, or counted by `increments`.
    pub fn emptied(
        &self,
        increments: &[Increment],
        victims: &[ShapeKey],
    ) -> Result<Vec<ContextSig>, ShapeError> {
        let touched: HashSet<ShapeKey> = increments.iter().map(|inc| inc.key).collect();
        let fed: HashSet<ContextSig> = increments.iter().map(|inc| inc.key.context).collect();
        let mut named = HashSet::new();
        let mut left: HashMap<ContextSig, usize> = HashMap::new();
        let mut emptied = Vec::new();
        for victim in victims {
            let entry = self.contexts.get(&victim.context);
            let invalid = touched.contains(victim) || !self.contains(victim);
            if invalid || !named.insert(*victim) {
                return Err(ShapeError::InvalidEviction);
            }
            let remaining = left
                .entry(victim.context)
                .or_insert_with(|| entry.map_or(0, |e| e.shapes.len()));
            *remaining = remaining
                .checked_sub(1)
                .ok_or(ShapeError::InvalidEviction)?;
            if *remaining == 0 && !fed.contains(&victim.context) {
                emptied.push(victim.context);
            }
        }
        Ok(emptied)
    }
}

impl Table {
    /// Validates changes against `budget` and makes every allocation before apply.
    ///
    /// # Errors
    /// `InvalidEviction` if eviction lists mismatch; `Budget` if over `budget` or OOM.
    pub fn prepare(
        &mut self,
        increments: Vec<Increment>,
        victims: Vec<ShapeKey>,
        dropped: Vec<ContextSig>,
        budget: usize,
    ) -> Result<Prepared, ShapeError> {
        if self.emptied(&increments, &victims)? != dropped {
            return Err(ShapeError::InvalidEviction);
        }
        let freed = dropped.len() * CONTEXT_BYTES + victims.len() * SHAPE_BYTES;
        let bytes = (self.bytes + self.growth(&increments))
            .checked_sub(freed)
            .ok_or(ShapeError::InvalidEviction)?;
        if bytes > budget {
            return Err(ShapeError::Budget);
        }
        let added = increments
            .iter()
            .filter(|inc| !self.contains(&inc.key))
            .count();
        let shapes = (self.shapes + added)
            .checked_sub(victims.len())
            .ok_or(ShapeError::InvalidEviction)?;
        let fresh = self.reserve(&increments)?;
        Ok(Prepared {
            increments,
            victims,
            dropped,
            fresh,
            bytes,
            shapes,
        })
    }
}

impl Table {
    fn reserve(
        &mut self,
        increments: &[Increment],
    ) -> Result<HashMap<ContextSig, ContextEntry>, ShapeError> {
        let mut per_context: HashMap<ContextSig, usize> = HashMap::new();
        for inc in increments.iter().filter(|inc| !self.contains(&inc.key)) {
            *per_context.entry(inc.key.context).or_default() += 1;
        }
        let mut fresh = HashMap::new();
        for (context, count) in per_context {
            if let Some(entry) = self.contexts.get_mut(&context) {
                entry
                    .shapes
                    .try_reserve(count)
                    .map_err(|_| ShapeError::Budget)?;
                continue;
            }
            let mut shapes = HashMap::new();
            shapes.try_reserve(count).map_err(|_| ShapeError::Budget)?;
            fresh.insert(
                context,
                ContextEntry {
                    total_observations: 0,
                    shapes,
                },
            );
        }
        self.contexts
            .try_reserve(fresh.len())
            .map_err(|_| ShapeError::Budget)?;
        Ok(fresh)
    }
}
