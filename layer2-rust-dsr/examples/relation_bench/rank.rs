//! What one probe scores against a pool of held-out vectors: the target
//! topic's recall in the top `TOP` (ties broken at random in expectation),
//! its mean rank, and the share of the top `TOP` taken by topics that must
//! not be pulled; each with its chance (a ranking that says nothing).
use super::score::{outcome, spread, RECALL_AT};

/// The top this many: what layer 2 would hand upward beside the direct hit.
pub const TOP: usize = RECALL_AT[0];

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    let denominator = norm(a) * norm(b);
    if denominator > 0.0 {
        dot / denominator
    } else {
        0.0
    }
}

/// One probe's outcome: `[recall, chance, mean rank, chance, foreign share,
/// chance, top-1 is a target, chance, 1 / rank of the first target,
/// chance]`.
pub type Sample = [f64; 10];

/// Expected rank (1 = first) of an item scored `score`: everything above it
/// plus the middle of its tied group.
fn expected_rank(scores: &[f32], score: f32) -> f64 {
    let above = scores
        .iter()
        .filter(|s| s.total_cmp(&score).is_gt())
        .count();
    let tied = scores
        .iter()
        .filter(|s| s.total_cmp(&score).is_eq())
        .count();
    above as f64 + (tied as f64 + 1.0) / 2.0
}

/// Expected number of `marked` items in the top `k`, over `k`.
fn top_share(scores: &[f32], marked: &[bool], k: usize) -> f64 {
    let mut sorted = scores.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let boundary = sorted[k.min(sorted.len()) - 1];
    let (mut above, mut above_marked, mut tied, mut tied_marked) = (0, 0, 0, 0);
    for (&score, &mark) in scores.iter().zip(marked) {
        if score.total_cmp(&boundary).is_gt() {
            above += 1;
            above_marked += usize::from(mark);
        } else if score.total_cmp(&boundary).is_eq() {
            tied += 1;
            tied_marked += usize::from(mark);
        }
    }
    let places = (k.min(scores.len()) - above) as f64;
    (above_marked as f64 + places * tied_marked as f64 / tied as f64) / k as f64
}

/// Ranks `pool` (index, topic) by cosine to `probe`, leaving out `exclude`.
/// `target` marks the topic wanted, `foreign` the topics that must not be
/// pulled. `None` when no target remains.
pub fn judge(
    probe: &[f32],
    vectors: &[Vec<f32>],
    pool: &[(usize, usize)],
    exclude: &[usize],
    target: impl Fn(usize) -> bool,
    foreign: impl Fn(usize) -> bool,
) -> Option<Sample> {
    let kept: Vec<&(usize, usize)> = pool.iter().filter(|(i, _)| !exclude.contains(i)).collect();
    let scores: Vec<f32> = kept
        .iter()
        .map(|&&(index, _)| cosine(probe, &vectors[index]))
        .collect();
    let wanted: Vec<bool> = kept.iter().map(|&&(_, topic)| target(topic)).collect();
    let marked: Vec<bool> = kept.iter().map(|&&(_, topic)| foreign(topic)).collect();
    let found = outcome(&scores, &wanted)?;
    let ranks: Vec<f64> = scores
        .iter()
        .zip(&wanted)
        .filter(|&(_, &w)| w)
        .map(|(&s, _)| expected_rank(&scores, s))
        .collect();
    let count = scores.len() as f64;
    let foreign_count = marked.iter().filter(|&&m| m).count() as f64;
    Some([
        found.recall[0],
        found.chance_recall[0],
        ranks.iter().sum::<f64>() / ranks.len() as f64,
        (count + 1.0) / 2.0,
        top_share(&scores, &marked, TOP),
        foreign_count / count,
        found.hit,
        found.chance_hit,
        found.reciprocal,
        found.chance_reciprocal,
    ])
}

/// One arm's samples on every seed.
#[derive(Debug, Clone, Default)]
pub struct Tally {
    pub seeds: Vec<Vec<Sample>>,
}

/// Mean over every sample, sd over the seeds' means, and the standard
/// error of the mean over every sample.
#[derive(Debug, Clone, Copy)]
pub struct Stat {
    pub mean: f64,
    pub sd: f64,
    pub se: f64,
}

impl Tally {
    fn all(&self) -> impl Iterator<Item = &Sample> {
        self.seeds.iter().flatten()
    }

    /// The statistic of `field(sample)`.
    pub fn stat(&self, field: impl Fn(&Sample) -> f64) -> Stat {
        let values: Vec<f64> = self.all().map(&field).collect();
        let (mean, sample_sd) = spread(&values);
        let per_seed: Vec<f64> = self
            .seeds
            .iter()
            .map(|seed| seed.iter().map(&field).sum::<f64>() / seed.len() as f64)
            .collect();
        Stat {
            mean,
            sd: spread(&per_seed).1,
            se: sample_sd / (values.len() as f64).sqrt(),
        }
    }

    pub fn samples(&self) -> usize {
        self.all().count()
    }
}
