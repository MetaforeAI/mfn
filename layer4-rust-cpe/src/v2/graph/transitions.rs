//! Directed transitions `a -> b` between memory IDs with the intervals between the
//! two memories' own times, as integer sums. One `Transitions` is a session's index,
//! another the pool's; both are sums over the same rows, so the order rows were
//! applied or restored in never changes them.
use mfn_core::v2::MemoryId;
use std::collections::BTreeMap;

/// One transition's occurrences: how many, and over the ones with a known interval
/// how many, their sum and their sum of squares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::v2) struct Stats {
    pub n: u64,
    pub timed: u64,
    pub sum_interval_us: u128,
    pub sum_interval_sq: u128,
}

impl Stats {
    fn add(&mut self, interval: Option<u64>) {
        self.n += 1;
        if let Some(interval) = interval {
            self.timed += 1;
            self.sum_interval_us += u128::from(interval);
            self.sum_interval_sq += square(interval);
        }
    }

    fn remove(&mut self, interval: Option<u64>) {
        self.n -= 1;
        if let Some(interval) = interval {
            self.timed -= 1;
            self.sum_interval_us -= u128::from(interval);
            self.sum_interval_sq -= square(interval);
        }
    }
}

fn square(value: u64) -> u128 {
    u128::from(value) * u128::from(value)
}

/// What an `add` created or a `remove` emptied, for the byte charge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::v2) struct Change {
    pub pair: bool,
    pub source: bool,
}

#[derive(Default)]
pub(in crate::v2) struct Transitions {
    pairs: BTreeMap<(MemoryId, MemoryId), Stats>,
    totals: BTreeMap<MemoryId, u64>,
}

impl Transitions {
    pub fn add(&mut self, source: MemoryId, target: MemoryId, interval: Option<u64>) -> Change {
        let total = self.totals.entry(source).or_default();
        let source_created = *total == 0;
        *total += 1;
        let stats = self.pairs.entry((source, target)).or_default();
        let pair_created = stats.n == 0;
        stats.add(interval);
        Change {
            pair: pair_created,
            source: source_created,
        }
    }
}

impl Transitions {
    /// Removes one occurrence `add` recorded; reports which entries it emptied.
    pub fn remove(&mut self, source: MemoryId, target: MemoryId, interval: Option<u64>) -> Change {
        let mut change = Change::default();
        if let Some(stats) = self.pairs.get_mut(&(source, target)) {
            stats.remove(interval);
            change.pair = stats.n == 0;
        }
        if change.pair {
            self.pairs.remove(&(source, target));
        }
        if let Some(total) = self.totals.get_mut(&source) {
            *total -= 1;
            change.source = *total == 0;
        }
        if change.source {
            self.totals.remove(&source);
        }
        change
    }
}

impl Transitions {
    /// `n_a`: the occurrences out of `source`, 0 when it has none.
    pub fn total(&self, source: MemoryId) -> u64 {
        self.totals.get(&source).copied().unwrap_or(0)
    }

    /// Every transition out of `source`, in target memory-ID order.
    pub fn targets(&self, source: MemoryId) -> impl Iterator<Item = (MemoryId, &Stats)> {
        let first = (source, MemoryId::new(1).expect("1 is a memory ID"));
        let last = (
            source,
            MemoryId::new(u64::MAX).expect("u64::MAX is a memory ID"),
        );
        let targets = self.pairs.range(first..=last);
        targets.map(|(pair, stats)| (pair.1, stats))
    }

    #[cfg(test)]
    pub fn pairs(&self) -> usize {
        self.pairs.len()
    }

    #[cfg(test)]
    pub fn sources(&self) -> usize {
        self.totals.len()
    }

    #[cfg(test)]
    pub fn entries(&self) -> impl Iterator<Item = (&(MemoryId, MemoryId), &Stats)> {
        self.pairs.iter()
    }
}
