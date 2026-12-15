//! Installing a prepared observation and restoring a table from checkpoint rows.
//! Apply moves only prepared values into pre-reserved capacity and never panics.
use super::{
    AttachSig, ContextEntry, ContextSig, Prepared, ShapeError, ShapeKey, ShapeStats, Table,
    CONTEXT_BYTES, SHAPE_BYTES,
};
use std::collections::HashMap;

impl Table {
    /// Applies a prepared observation at `seen_us`, then removes victims and dropped contexts.
    pub fn apply(&mut self, mut prepared: Prepared, seen_us: u64) {
        for inc in &prepared.increments {
            let entry = self
                .contexts
                .entry(inc.key.context)
                .or_insert_with(|| prepared.fresh.remove(&inc.key.context).unwrap_or_default());
            entry.total_observations = entry.total_observations.saturating_add(inc.times);
            entry
                .shapes
                .entry(inc.key.attach)
                .and_modify(|stats| {
                    stats.support = stats.support.saturating_add(inc.times);
                    stats.last_seen_us = stats.last_seen_us.max(seen_us);
                })
                .or_insert(ShapeStats {
                    support: inc.times,
                    last_seen_us: seen_us,
                });
        }
        for victim in &prepared.victims {
            if let Some(entry) = self.contexts.get_mut(&victim.context) {
                entry.shapes.remove(&victim.attach);
            }
        }
        for context in &prepared.dropped {
            self.contexts.remove(context);
        }
        self.bytes = prepared.bytes;
        self.shapes = prepared.shapes;
    }
}

impl Table {
    /// Restores one context row from a checkpoint.
    ///
    /// # Errors
    /// `InvalidRow` on zero total or duplicate context; `Budget` past `budget`.
    pub fn restore_context(
        &mut self,
        context: ContextSig,
        total_observations: u64,
        budget: usize,
    ) -> Result<(), ShapeError> {
        if total_observations == 0 || self.contexts.contains_key(&context) {
            return Err(ShapeError::InvalidRow);
        }
        let bytes = self.bytes + CONTEXT_BYTES;
        if bytes > budget {
            return Err(ShapeError::Budget);
        }
        self.contexts
            .try_reserve(1)
            .map_err(|_| ShapeError::Budget)?;
        self.contexts.insert(
            context,
            ContextEntry {
                total_observations,
                shapes: HashMap::new(),
            },
        );
        self.bytes = bytes;
        Ok(())
    }
}

impl Table {
    /// Restores one shape row from a checkpoint; its owning context must already exist.
    ///
    /// # Errors
    /// `InvalidRow` on missing context, invalid attach bits, zero/excess support, or duplicate.
    pub fn restore_shape(
        &mut self,
        key: ShapeKey,
        stats: ShapeStats,
        budget: usize,
    ) -> Result<(), ShapeError> {
        AttachSig::checked(key.attach.bits(), key.context.len())
            .map_err(|_| ShapeError::InvalidRow)?;
        if stats.support == 0 {
            return Err(ShapeError::InvalidRow);
        }
        let bytes = self.bytes + SHAPE_BYTES;
        if bytes > budget {
            return Err(ShapeError::Budget);
        }
        let entry = self
            .contexts
            .get_mut(&key.context)
            .ok_or(ShapeError::InvalidRow)?;
        if entry.shapes.contains_key(&key.attach) || stats.support > entry.total_observations {
            return Err(ShapeError::InvalidRow);
        }
        entry
            .shapes
            .try_reserve(1)
            .map_err(|_| ShapeError::Budget)?;
        entry.shapes.insert(key.attach, stats);
        self.bytes = bytes;
        self.shapes += 1;
        Ok(())
    }
}

impl Table {
    /// Post-restore invariant: every stored context holds at least one shape
    /// and its live support total never exceeds `total_observations`.
    pub fn restored(&self) -> Result<(), ShapeError> {
        for entry in self.contexts.values() {
            if entry.shapes.is_empty() {
                return Err(ShapeError::InvalidRow);
            }
            let sum: u128 = entry.shapes.values().map(|s| u128::from(s.support)).sum();
            if sum > u128::from(entry.total_observations) {
                return Err(ShapeError::InvalidRow);
            }
        }
        Ok(())
    }
}
