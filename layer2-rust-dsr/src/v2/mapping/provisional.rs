//! Provisional state: what a mapping has learned that rests on too few
//! inputs to leave layer 2.
//!
//! Every vector a mapping keeps in the embedding space (the running centre,
//! a `grown` unit's centre, a `sparse` column's feed-forward weights) is
//! derived from the embeddings it learned from. Since it was last
//! published, such a vector `v` is exactly `v = p + sum_i a_i x_i`: `p` is
//! made of published vectors (public already), `x_i` is input `i` as the
//! vector met it and `a_i >= 0` is its share. Every move keeps the shares
//! exact: a win of input `x` at rate `r`, `v' = ((1 - r) v + r x) / |..|`,
//! scales every share by `(1 - r) / |..|` and adds `r / |..|` to `x`'s; a
//! pull toward another vector adds that vector's shares in proportion to
//! the pull; a merge adds the absorbed vector's in proportion to its weight.
//!
//! An input COUNTS when its share is at least [`SHARE_FLOOR`] of the
//! largest share any one input may hold. A vector is published only once
//! at least [`PUBLISH_AFTER`] inputs count, so what changed since it was
//! last published (`v - p`) is never one input, nor one input and others
//! that barely moved it. Until then it is provisional: learning uses it,
//! but it lives in memory only. Nothing journalled, checkpointed or read
//! (`activate`, `readout`, `relation`, `code`, `direction`) sees it; a
//! restart loses it.
//!
//! Shares are kept by fingerprint: the bits of an input's direction, or of
//! the recent input it is a copy of (`super::recent`). An input already
//! among what moved a vector since it was last published neither moves it
//! nor gains a share again until it is published; the centre counts an
//! input once for as long as it is recent. So a memory that keeps
//! arriving, or copies of one memory, are one input.
//! An embedding met within cosine [`ALREADY_THERE`] of the vector it would
//! move does not move it: it is that vector already. A provisional vector
//! holds at most [`MAX_SHARES`] shares, all dropped when it is published.
use super::math::{dot, normalize};

/// The fewest inputs that must count before a vector that moved since it
/// was last published is published again (or for the first time).
pub const PUBLISH_AFTER: usize = 4;

/// An input counts when its share is at least this fraction of the largest
/// share: it moved the vector at least half as much as the input that
/// moved it most.
pub const SHARE_FLOOR: f64 = 0.5;

/// An embedding met at this cosine or closer to a unit-length vector it
/// would move is that vector already: it moves nothing.
pub const ALREADY_THERE: f32 = 0.999;

/// The most shares one provisional vector tells apart; past it the
/// smallest are pooled (`Shares::pooled`) and count as one input's share
/// that may belong to any input.
pub const MAX_SHARES: usize = 64;

/// A 64-bit FNV-1a fingerprint of a direction's bits: tells inputs apart
/// in memory, never stored.
pub(crate) fn fingerprint(direction: &[f32]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for value in direction {
        for byte in value.to_bits().to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// How one move changed a unit-length vector `v` toward a unit-length
/// `target`: `v' = (keep * v + toward * target) / length`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Move {
    pub(crate) keep: f32,
    pub(crate) toward: f32,
    pub(crate) length: f32,
}

impl Move {
    fn parts(self) -> (f64, f64) {
        let length = f64::from(self.length);
        (
            f64::from(self.keep) / length,
            f64::from(self.toward) / length,
        )
    }
}

/// Moves the unit-length `vector` toward the unit-length `target` by
/// `rate`, back to unit length. Nothing when the rate is not positive or
/// the target is within [`ALREADY_THERE`] of the vector.
pub(crate) fn approach(vector: &mut [f32], target: &[f32], rate: f32) -> Option<Move> {
    if rate <= 0.0 || dot(vector, target) >= ALREADY_THERE {
        return None;
    }
    for (value, &toward) in vector.iter_mut().zip(target) {
        *value += rate * (toward - *value);
    }
    let length = normalize(vector);
    Some(Move {
        keep: 1.0 - rate,
        toward: rate,
        length,
    })
}

/// The shares of the inputs a provisional vector moved with since it was
/// last published, by fingerprint ascending, and the pooled share of those
/// it no longer tells apart.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Shares {
    entries: Vec<(u64, f64)>,
    pooled: f64,
}

impl Shares {
    /// A vector that is the input `print` and nothing else.
    #[cfg(test)]
    pub(crate) fn of(print: u64) -> Self {
        Self {
            entries: vec![(print, 1.0)],
            pooled: 0.0,
        }
    }

    /// Adds `share` to the input `print`'s.
    pub(crate) fn credit(&mut self, print: u64, share: f64) {
        if share.is_nan() || share <= 0.0 {
            return;
        }
        match self.entries.binary_search_by_key(&print, |&(key, _)| key) {
            Ok(at) => self.entries[at].1 += share,
            Err(at) => self.entries.insert(at, (print, share)),
        }
        self.bound();
    }
}

impl Shares {
    /// Whether the input `print` is among what moved the vector since it
    /// was last published.
    pub(crate) fn holds(&self, print: u64) -> bool {
        (self.entries.binary_search_by_key(&print, |&(key, _)| key)).is_ok()
    }

    /// The vector moved by `step` toward the input `print`.
    pub(crate) fn moved_to_input(&mut self, step: Move, print: u64) {
        let (keep, toward) = step.parts();
        self.scale(keep);
        self.credit(print, toward);
    }

    /// The vector moved by `step` toward a vector whose shares were `other`.
    pub(crate) fn moved_to(&mut self, step: Move, other: &Self) {
        let (keep, toward) = step.parts();
        self.scale(keep);
        self.pooled += toward * other.pooled;
        for &(print, share) in &other.entries {
            self.credit(print, toward * share);
        }
    }

    fn scale(&mut self, factor: f64) {
        self.entries
            .iter_mut()
            .for_each(|(_, share)| *share *= factor);
        self.pooled *= factor;
    }

    /// Past [`MAX_SHARES`], the smallest share is pooled.
    fn bound(&mut self) {
        while self.entries.len() > MAX_SHARES {
            let smallest = self.entries.iter().enumerate().min_by(|a, b| {
                let (a, b) = (a.1, b.1);
                a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))
            });
            let Some((at, _)) = smallest else { return };
            self.pooled += self.entries.remove(at).1;
        }
    }
}

impl Shares {
    /// The inputs that count: those whose share is at least
    /// [`SHARE_FLOOR`] of the largest share any one input may hold (the
    /// largest told apart plus all that is pooled, which may be its).
    pub(crate) fn counted(&self) -> usize {
        let largest = self.entries.iter().map(|&(_, share)| share);
        let top = largest.fold(0.0, f64::max) + self.pooled;
        let floor = SHARE_FLOOR * top;
        self.entries.iter().filter(|&&(_, s)| s >= floor).count()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.pooled == 0.0
    }

    /// Enough inputs count to publish.
    pub(crate) fn ready(&self) -> bool {
        self.counted() >= PUBLISH_AFTER
    }

    /// Nothing unpublished moved it, or enough inputs count to publish.
    pub(crate) fn publishable(&self) -> bool {
        self.is_empty() || self.ready()
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.pooled = 0.0;
    }

    /// The shares told apart, for tests.
    #[cfg(test)]
    pub(crate) fn values(&self) -> Vec<f64> {
        self.entries.iter().map(|&(_, share)| share).collect()
    }

    /// How many shares are told apart.
    #[cfg(test)]
    pub(crate) fn told_apart(&self) -> usize {
        self.entries.len()
    }
}

/// The provisional part of a running mean: the shares (counts) of the
/// inputs it observed since it was last published, and their sum.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Observed {
    shares: Shares,
    sum: Vec<f64>,
    count: u64,
}

impl Observed {
    /// The mean observed `embedding` (unit length), the input `print`.
    pub(crate) fn observe(&mut self, embedding: &[f32], print: u64) {
        self.sum.resize(embedding.len(), 0.0);
        let each = self.sum.iter_mut().zip(embedding);
        each.for_each(|(total, &value)| *total += f64::from(value));
        self.count += 1;
        self.shares.credit(print, 1.0);
    }

    fn length(&self) -> f64 {
        self.sum
            .iter()
            .map(|value| value * value)
            .sum::<f64>()
            .sqrt()
    }

    /// Enough inputs count, and together they are not one direction: the
    /// length of their mean is below [`ALREADY_THERE`] (unit inputs within
    /// that cosine of one another have a mean at least that long).
    pub(crate) fn ready(&self) -> bool {
        let spread = self.length() < f64::from(ALREADY_THERE) * self.count as f64;
        spread && self.shares.ready()
    }

    pub(crate) fn clear(&mut self) {
        self.shares.clear();
        self.sum.clear();
        self.count = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        approach, fingerprint, Move, Observed, Shares, ALREADY_THERE, MAX_SHARES, PUBLISH_AFTER,
    };

    fn step(rate: f32) -> Move {
        Move {
            keep: 1.0 - rate,
            toward: rate,
            length: 1.0,
        }
    }

    #[test]
    fn an_input_counts_only_within_a_factor_of_two_of_the_largest() {
        let mut shares = Shares::of(1);
        assert!(!shares.publishable());
        for print in 2..=PUBLISH_AFTER as u64 {
            shares.moved_to_input(step(0.5), print);
        }
        assert_eq!(shares.counted(), 2, "halving rates: only the last two");
        let mut even = Shares::of(1);
        for (print, rate) in (2..=PUBLISH_AFTER as u64).zip([0.5, 1.0 / 3.0, 0.25]) {
            even.moved_to_input(step(rate), print);
        }
        assert!(even.ready() && even.publishable(), "a running mean");
        even.clear();
        assert!(even.is_empty() && even.publishable());
    }

    #[test]
    fn a_pull_credits_in_proportion_to_its_rate() {
        let mut other = Shares::of(10);
        for print in 11..14 {
            other.credit(print, 1.0);
        }
        assert!(other.ready());
        let mut pulled = Shares::of(1);
        pulled.moved_to(step(0.001), &other);
        assert_eq!(pulled.counted(), 1, "a slight pull counts nothing");
        let mut published = Shares::default();
        published.moved_to(step(0.001), &other);
        assert!(published.ready(), "the change is the other's mixture");
    }

    #[test]
    fn past_the_bound_the_pooled_shares_count_against_every_input() {
        let mut shares = Shares::default();
        for print in 0..(MAX_SHARES as u64 + 8) {
            shares.credit(print, 1.0);
        }
        assert_eq!(shares.told_apart(), MAX_SHARES);
        assert_eq!(shares.counted(), 0, "eight pooled could be one input's");
    }

    #[test]
    fn an_embedding_at_the_vector_moves_nothing() {
        let mut vector = vec![1.0f32, 0.0, 0.0];
        let near = [1.0f32, 0.02, 0.0];
        let length = near.iter().map(|v| v * v).sum::<f32>().sqrt();
        let near: Vec<f32> = near.iter().map(|v| v / length).collect();
        assert!(near[0] >= ALREADY_THERE);
        assert_eq!(approach(&mut vector, &near, 0.5), None);
        assert_eq!(vector, [1.0, 0.0, 0.0]);
        let moved = approach(&mut vector, &[0.0, 1.0, 0.0], 0.5).expect("a move");
        assert_eq!((moved.keep, moved.toward), (0.5, 0.5));
        assert!((moved.length - 0.5f32.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn a_mean_of_one_direction_is_not_published() {
        let mut observed = Observed::default();
        for print in 0..8u64 {
            let tiny = 1e-4 * print as f32;
            let length = (1.0 + tiny * tiny).sqrt();
            observed.observe(&[1.0 / length, tiny / length, 0.0], print);
        }
        assert!(!observed.ready(), "eight near-copies of one direction");
        observed.clear();
        let half = 0.5f32.sqrt();
        let apart = [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [half, half, 0.0],
        ];
        for (print, unit) in (0u64..).zip(apart) {
            observed.observe(&unit, print);
        }
        assert!(observed.ready(), "four apart");
    }

    /// For inputs at right angles a vector is `sum_i a_i e_i`, at cosine
    /// `a_j / |a|` to input j: with 4 inputs counted, none is nearer than
    /// `1 / sqrt(1 + 3/4)`.
    #[test]
    fn with_four_counted_no_input_at_right_angles_is_nearer_than_0_756() {
        let mut stream = crate::v2::mapping::Stream::new(3, 3);
        let mut checked = 0;
        for _ in 0..20_000 {
            let mut shares = Shares::default();
            for print in 0..4 + stream.below(6) as u64 {
                shares.credit(print, f64::from(stream.symmetric().abs()) + 1e-6);
            }
            if !shares.ready() {
                continue;
            }
            let values = shares.values();
            let largest = values.iter().copied().fold(0.0, f64::max);
            let length = values.iter().map(|v| v * v).sum::<f64>().sqrt();
            assert!(
                largest / length <= 1.0 / 1.75f64.sqrt() + 1e-12,
                "{values:?}"
            );
            checked += 1;
        }
        assert!(checked > 1000, "{checked} sets with 4 counted");
    }

    #[test]
    fn a_fingerprint_follows_every_bit() {
        let one = [0.5f32, -0.25, 0.125];
        let mut other = one;
        other[2] = f32::from_bits(other[2].to_bits() ^ 1);
        assert_eq!(fingerprint(&one), fingerprint(&one));
        assert_ne!(fingerprint(&one), fingerprint(&other));
    }
}
