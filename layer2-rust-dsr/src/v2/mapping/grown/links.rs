//! The three kinds of learned connection between grown units, each a local
//! decaying Hebbian row (`row <- (1 - r) row + r post`, rate r = learning
//! rate * pre activity, at most `fan_out` entries):
//! - feed-forward, keyed on a (context unit, input unit) PAIR: "under this
//!   context, this input leads to" the units of what was used. The pair key
//!   is the conjunction: an input's outgoing links differ per context unit.
//! - recurrence rows are retained in the experimental codec but no longer learned
//!   or read: temporal sequence modeling belongs to L4.
//! - gravity, symmetric between units that fire in the same code; learned
//!   only when the activation reads it (`spread` above zero).
//! - affinity (event gravity), from each unit of one embedding of an event
//!   to the units of the event's other embeddings; learned only when
//!   `event_gravity` is above zero.
use super::super::math::{add_rows, hebbian, merge_codes, Code};
use std::collections::BTreeMap;

/// Reserved context key for unconditional relations, independent of context.
pub(crate) const NO_CONTEXT: u32 = u32::MAX;

/// One feed-forward row: target weights and how many teaching updates
/// backed this `(context, input)` pair (saturating).
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct FeedRow {
    pub(crate) weights: Code,
    pub(crate) support: u32,
}

#[cfg(test)]
impl FeedRow {
    pub(crate) fn new(weights: Code, support: u32) -> Self {
        Self { weights, support }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Links {
    pub(crate) feed_forward: BTreeMap<(u32, u32), FeedRow>,
    pub(crate) recurrence: BTreeMap<u32, Code>,
    pub(crate) gravity: BTreeMap<u32, Code>,
    pub(crate) affinity: BTreeMap<u32, Code>,
}

/// Learning parameters every update shares.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rule {
    pub(crate) rate: f32,
    pub(crate) fan_out: usize,
}

fn update(row: &mut Code, post: &Code, rate: f32, fan_out: usize) {
    *row = hebbian(row, post, rate, fan_out);
}

impl Links {
    /// Every (context unit, input unit) pair learns that it leads to `used`.
    pub(crate) fn lead(&mut self, context: &Code, input: &Code, used: &Code, rule: Rule) {
        for &(context_unit, context_weight) in context {
            for &(input_unit, input_weight) in input {
                let rate = rule.rate * context_weight * input_weight;
                let row = self
                    .feed_forward
                    .entry((context_unit, input_unit))
                    .or_default();
                update(&mut row.weights, used, rate, rule.fan_out);
                row.support = row.support.saturating_add(1);
            }
        }
    }
}

impl Links {
    /// What fired together wires both ways: the (context unit, input unit)
    /// pairs learn the merged code of `apart` (the used items other than
    /// the input itself again), and each of those items' units learns the
    /// input's code under the same context. Nothing apart, or an input
    /// with no units (no unit covers it or lies near it): nothing learned,
    /// nothing decays.
    pub(crate) fn relate(&mut self, context: &Code, input: &Code, apart: &[Code], rule: Rule) {
        if apart.is_empty() || input.is_empty() {
            return;
        }
        self.lead(context, input, &merge_codes(apart), rule);
        for other in apart {
            self.lead(context, other, input, rule);
        }
    }

    /// Units of one code learn each other (not themselves).
    pub(crate) fn attract(&mut self, code: &Code, rule: Rule) {
        for &(unit, weight) in code {
            let others: Code = code
                .iter()
                .copied()
                .filter(|&(other, _)| other != unit)
                .collect();
            if others.is_empty() {
                continue;
            }
            let row = self.gravity.entry(unit).or_default();
            update(row, &others, rule.rate * weight, rule.fan_out);
        }
    }
}

impl Links {
    /// Event gravity: every unit of `codes[e]` learns the merged code of the
    /// other embeddings of the event (itself left out), at its own weight.
    pub(crate) fn affine(&mut self, codes: &[&Code], rule: Rule) {
        for (index, code) in codes.iter().enumerate() {
            let others: Vec<Code> = codes
                .iter()
                .enumerate()
                .filter(|&(other, _)| other != index)
                .map(|(_, other)| (*other).clone())
                .collect();
            let others = merge_codes(&others);
            for &(unit, weight) in code.iter() {
                let post: Code = others.iter().copied().filter(|&(o, _)| o != unit).collect();
                if post.is_empty() {
                    continue;
                }
                let row = self.affinity.entry(unit).or_default();
                update(row, &post, rule.rate * weight, rule.fan_out);
            }
        }
    }
}

/// `row` with unit `gone` renamed `keep` (duplicates summed), unit ascending.
fn rename(row: &Code, gone: u32, keep: u32) -> Code {
    let (moved, rest): (Code, Code) = row.iter().partition(|&&(unit, _)| unit == gone);
    let renamed: Code = moved
        .into_iter()
        .map(|(_, weight)| (keep, weight))
        .collect();
    add_rows(&rest, &renamed, 1.0)
}

/// Two rows for one key after a merge: their mean, or the one that exists.
fn combine(a: Option<Code>, b: Code, fan_out: usize) -> Code {
    match a {
        Some(existing) => {
            let summed = add_rows(&existing, &b, 1.0);
            let halved: Code = summed.into_iter().map(|(u, w)| (u, w * 0.5)).collect();
            hebbian(&halved, &[], 0.0, fan_out)
        }
        None => b,
    }
}

/// Two feed-forward rows for one key after a merge: mean weights and
/// saturating sum of support counts.
fn combine_feed(a: Option<FeedRow>, b: FeedRow, fan_out: usize) -> FeedRow {
    match a {
        Some(existing) => FeedRow {
            weights: combine(Some(existing.weights), b.weights, fan_out),
            support: existing.support.saturating_add(b.support),
        },
        None => b,
    }
}

impl Links {
    /// Unit `id` is gone: no key and no row entry names it.
    pub(crate) fn drop_unit(&mut self, id: u32) {
        self.feed_forward
            .retain(|&(context, input), _| context != id && input != id);
        self.recurrence.remove(&id);
        self.gravity.remove(&id);
        self.affinity.remove(&id);
        for row in self.feed_forward.values_mut() {
            row.weights.retain(|&(unit, _)| unit != id);
        }
        let rows = self
            .recurrence
            .values_mut()
            .chain(self.gravity.values_mut())
            .chain(self.affinity.values_mut());
        rows.for_each(|row| row.retain(|&(unit, _)| unit != id));
    }

    /// `gone` merged into `keep`: rename it in keys and rows.
    pub(crate) fn merge_unit(&mut self, keep: u32, gone: u32, fan_out: usize) {
        let rename_key = |unit: u32| if unit == gone { keep } else { unit };
        let old = std::mem::take(&mut self.feed_forward);
        for ((context, input), row) in old {
            let key = (rename_key(context), rename_key(input));
            let next = FeedRow {
                weights: rename(&row.weights, gone, keep),
                support: row.support,
            };
            let merged = combine_feed(self.feed_forward.remove(&key), next, fan_out);
            self.feed_forward.insert(key, merged);
        }
        for table in [&mut self.recurrence, &mut self.gravity, &mut self.affinity] {
            let old = std::mem::take(table);
            for (unit, row) in old {
                let row = rename(&row, gone, keep);
                let merged = combine(table.remove(&rename_key(unit)), row, fan_out);
                table.insert(rename_key(unit), merged);
            }
        }
        for table in [&mut self.gravity, &mut self.affinity] {
            if let Some(row) = table.get_mut(&keep) {
                row.retain(|&(unit, _)| unit != keep);
            }
        }
    }
}

/// `row` without the entries `kept` does not keep.
fn kept_row(row: &Code, kept: &impl Fn(u32) -> bool) -> Code {
    row.iter()
        .copied()
        .filter(|&(unit, _)| kept(unit))
        .collect()
}

impl Links {
    /// The connections among the units `kept` keeps: a row keyed by any
    /// other unit is left out, and so is every entry naming one ("no
    /// context" is kept).
    pub(crate) fn restricted(&self, kept: impl Fn(u32) -> bool) -> Self {
        let feed_forward = self
            .feed_forward
            .iter()
            .filter(|((context, input), _)| {
                (*context == NO_CONTEXT || kept(*context)) && kept(*input)
            })
            .map(|(&key, row)| {
                let restricted = FeedRow {
                    weights: kept_row(&row.weights, &kept),
                    support: row.support,
                };
                (key, restricted)
            })
            .collect();
        let table = |table: &BTreeMap<u32, Code>| -> BTreeMap<u32, Code> {
            let rows = table.iter().filter(|(unit, _)| kept(**unit));
            rows.map(|(&unit, row)| (unit, kept_row(row, &kept)))
                .collect()
        };
        Self {
            feed_forward,
            recurrence: table(&self.recurrence),
            gravity: table(&self.gravity),
            affinity: table(&self.affinity),
        }
    }
}

impl Links {
    /// Stored (unit, weight) entries over every table.
    pub(crate) fn entries(&self) -> usize {
        let feed: usize = self
            .feed_forward
            .values()
            .map(|row| row.weights.len())
            .sum();
        let other: usize = self
            .recurrence
            .values()
            .chain(self.gravity.values())
            .chain(self.affinity.values())
            .map(Vec::len)
            .sum();
        feed + other
    }
}
