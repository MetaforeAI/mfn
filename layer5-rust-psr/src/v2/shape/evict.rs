//! Bounded forgetting for Format-5 shape tables.
//! When an observation would exceed a pool's byte budget, uncounted shapes are
//! ranked least `support` first, oldest `last_seen_us` second, and deterministic
//! `ShapeKey` order third, freeing down to `budget - budget / 32`.
use super::{ContextSig, Increment, ShapeError, ShapeKey, Table, CONTEXT_BYTES, SHAPE_BYTES};
use std::collections::{HashMap, HashSet};

type Ranked = (u64, u64, ShapeKey);

/// Selects deterministic eviction victims so the table fits `budget`.
///
/// # Errors
/// `Budget` when no eviction makes room (unreachable above `MIN_POOL_BUDGET`).
pub fn select(
    table: &Table,
    increments: &[Increment],
    budget: usize,
) -> Result<Vec<ShapeKey>, ShapeError> {
    let after = table.bytes() + table.growth(increments);
    if after <= budget {
        return Ok(Vec::new());
    }
    let must_free = after - (budget - budget / 32);
    let ranked = ranked(table, increments)?;
    let fed: HashSet<ContextSig> = increments.iter().map(|inc| inc.key.context).collect();
    let mut left: HashMap<ContextSig, usize> = HashMap::new();
    let mut freed = 0;
    let mut victims = Vec::new();
    for (_, _, key) in ranked {
        let entry = table
            .entry(&key.context)
            .ok_or(ShapeError::InvalidEviction)?;
        let remaining = left.entry(key.context).or_insert(entry.shapes.len());
        *remaining -= 1;
        freed += SHAPE_BYTES;
        if *remaining == 0 && !fed.contains(&key.context) {
            freed += CONTEXT_BYTES;
        }
        victims.push(key);
        if freed >= must_free {
            return Ok(victims);
        }
    }
    Err(ShapeError::Budget)
}

fn ranked(table: &Table, increments: &[Increment]) -> Result<Vec<Ranked>, ShapeError> {
    let touched: HashSet<ShapeKey> = increments.iter().map(|inc| inc.key).collect();
    let mut out = Vec::new();
    out.try_reserve_exact(table.shapes())
        .map_err(|_| ShapeError::Budget)?;
    let all = table.contexts.iter().flat_map(|(context, entry)| {
        entry.shapes.iter().map(move |(attach, stats)| {
            let key = ShapeKey {
                context: *context,
                attach: *attach,
            };
            (stats.support, stats.last_seen_us, key)
        })
    });
    out.extend(all.filter(|(_, _, key)| !touched.contains(key)));
    out.sort_unstable();
    Ok(out)
}
