//! Ranking outcomes with ties broken uniformly at random, in expectation, so
//! a scorer that says nothing (all ties) scores exactly chance.

/// The candidate counts recall is read at: what layer 1 would hand upward.
pub const RECALL_AT: [usize; 2] = [10, 50];

/// One ranking: P(top-1 is a target) and E[1 / rank of the first target],
/// with the same two numbers for a uniformly random ranking.
#[derive(Debug, Clone, Copy, Default)]
pub struct Outcome {
    pub hit: f64,
    pub reciprocal: f64,
    pub chance_hit: f64,
    pub chance_reciprocal: f64,
    /// Share of the targets among the top `RECALL_AT[i]`, and its chance.
    pub recall: [f64; 2],
    pub chance_recall: [f64; 2],
}

/// E[1 / (ahead + 1 + K)] where K counts the tied non-targets before the
/// first of `targets` tied targets in a random order of `targets + others`.
fn expected_reciprocal(ahead: usize, targets: usize, others: usize) -> f64 {
    let total = targets + others;
    let mut probability = targets as f64 / total as f64;
    let mut expectation = 0.0;
    for before in 0..=others {
        expectation += probability / (ahead + 1 + before) as f64;
        if before == others {
            break;
        }
        probability *= (others - before) as f64 / (total - before - 1) as f64;
    }
    expectation
}

/// The outcome of ranking by `scores` (higher first) when `target[i]` marks
/// the wanted items. `None` when no item is a target.
pub fn outcome(scores: &[f32], target: &[bool]) -> Option<Outcome> {
    let best = scores
        .iter()
        .zip(target)
        .filter(|&(_, &wanted)| wanted)
        .map(|(&score, _)| score)
        .max_by(f32::total_cmp)?;
    let (mut ahead, mut tied_targets, mut tied_others) = (0, 0, 0);
    for (&score, &wanted) in scores.iter().zip(target) {
        match (score.total_cmp(&best), wanted) {
            (std::cmp::Ordering::Greater, false) => ahead += 1,
            (std::cmp::Ordering::Equal, true) => tied_targets += 1,
            (std::cmp::Ordering::Equal, false) => tied_others += 1,
            _ => {}
        }
    }
    let targets = target.iter().filter(|&&wanted| wanted).count();
    let hit = if ahead > 0 {
        0.0
    } else {
        tied_targets as f64 / (tied_targets + tied_others) as f64
    };
    Some(Outcome {
        hit,
        reciprocal: expected_reciprocal(ahead, tied_targets, tied_others),
        chance_hit: targets as f64 / scores.len() as f64,
        chance_reciprocal: expected_reciprocal(0, targets, scores.len() - targets),
        recall: RECALL_AT.map(|k| expected_recall(scores, target, k)),
        chance_recall: RECALL_AT.map(|k| k.min(scores.len()) as f64 / scores.len() as f64),
    })
}

/// E[share of the targets in the top `k`]: everything strictly above the
/// `k`-th score is in; the tied group at it fills the remaining places at
/// random.
fn expected_recall(scores: &[f32], target: &[bool], k: usize) -> f64 {
    let targets = target.iter().filter(|&&wanted| wanted).count();
    if k >= scores.len() {
        return 1.0;
    }
    let mut sorted = scores.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let boundary = sorted[k - 1];
    let (mut above, mut above_targets, mut tied, mut tied_targets) = (0, 0, 0, 0);
    for (&score, &wanted) in scores.iter().zip(target) {
        match score.total_cmp(&boundary) {
            std::cmp::Ordering::Greater => {
                above += 1;
                above_targets += usize::from(wanted);
            }
            std::cmp::Ordering::Equal => {
                tied += 1;
                tied_targets += usize::from(wanted);
            }
            std::cmp::Ordering::Less => {}
        }
    }
    let places = (k - above) as f64;
    let expected = above_targets as f64 + places * tied_targets as f64 / tied as f64;
    expected / targets as f64
}

/// Mean, sample standard deviation.
pub fn spread(values: &[f64]) -> (f64, f64) {
    let count = values.len() as f64;
    let mean = values.iter().sum::<f64>() / count;
    if values.len() < 2 {
        return (mean, 0.0);
    }
    let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (count - 1.0);
    (mean, variance.sqrt())
}

/// Whether `observed` (a mean of `trials` outcomes) beats `chance` by more
/// than three binomial standard errors.
pub fn beats_chance(observed: f64, chance: f64, trials: usize) -> bool {
    let error = (chance * (1.0 - chance) / trials as f64).sqrt();
    observed - chance > 3.0 * error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_ties_score_exactly_chance() {
        let scores = [0.5f32; 10];
        let mut target = [false; 10];
        target[2] = true;
        target[7] = true;
        let found = outcome(&scores, &target).unwrap();
        assert!((found.hit - found.chance_hit).abs() < 1e-12);
        assert!((found.reciprocal - found.chance_reciprocal).abs() < 1e-12);
    }

    #[test]
    fn recall_counts_targets_in_the_top_k_and_ties_at_chance() {
        let mut target = [false; 60];
        target[..5].iter_mut().for_each(|wanted| *wanted = true);
        let mut scores = [0.0f32; 60];
        scores[..5].iter_mut().for_each(|score| *score = 1.0);
        let found = outcome(&scores, &target).unwrap();
        assert_eq!(found.recall, [1.0, 1.0]);
        let tied = outcome(&[0.5f32; 60], &target).unwrap();
        assert!((tied.recall[0] - tied.chance_recall[0]).abs() < 1e-12);
        assert!((tied.recall[1] - 50.0 / 60.0).abs() < 1e-12);
    }

    #[test]
    fn a_strict_first_target_scores_one() {
        let found = outcome(&[0.9, 0.1, 0.2], &[true, false, false]).unwrap();
        assert_eq!((found.hit, found.reciprocal), (1.0, 1.0));
    }
}
