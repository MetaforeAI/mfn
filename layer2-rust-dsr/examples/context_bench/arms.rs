//! What is ranked: every arm turns a query (input under a context) and a
//! candidate (a pool vector, no context) into vectors compared by cosine.
//! Each query is ranked twice: against the reported split's pool of topic
//! vectors, and against the whole store (every document, all splits).
use super::data::Corpus;
use super::score::{outcome, Outcome};
use super::task::{Part, Step, Task};

pub trait Scorer {
    fn query(&self, input: &[f32], context: &[&[f32]]) -> Vec<f32>;
    fn candidate(&self, vector: &[f32]) -> Vec<f32>;
    /// The probe for a pool vector with no context (the no-harm check).
    fn alone(&self, vector: &[f32]) -> Vec<f32> {
        self.candidate(vector)
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norms =
        a.iter().map(|x| x * x).sum::<f32>().sqrt() * b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norms > 0.0 {
        dot / norms
    } else {
        0.0
    }
}

/// Plain cosine on the raw input; the context is ignored.
pub struct Raw;

impl Scorer for Raw {
    fn query(&self, input: &[f32], _: &[&[f32]]) -> Vec<f32> {
        input.to_vec()
    }

    fn candidate(&self, vector: &[f32]) -> Vec<f32> {
        vector.to_vec()
    }
}

/// `input + context_weight * mean(context)`, nothing learned. A weight of
/// `f32::INFINITY` means the context mean alone.
pub struct LinearMix {
    pub context_weight: f32,
}

impl Scorer for LinearMix {
    fn query(&self, input: &[f32], context: &[&[f32]]) -> Vec<f32> {
        let mut mean = vec![0.0f32; input.len()];
        for item in context {
            mean.iter_mut()
                .zip(*item)
                .for_each(|(m, v)| *m += v / context.len() as f32);
        }
        if self.context_weight.is_infinite() {
            return mean;
        }
        let mix = input
            .iter()
            .zip(&mean)
            .map(|(x, m)| x + self.context_weight * m);
        mix.collect()
    }

    fn candidate(&self, vector: &[f32]) -> Vec<f32> {
        vector.to_vec()
    }
}

/// One split's outcomes for one arm.
#[derive(Default)]
pub struct Scores {
    /// Conjunctive: target = rule(context, topic).
    pub conjunctive: Vec<Outcome>,
    /// Same input under two contexts, both top-1 right: (P, chance).
    pub pairs: Vec<(f64, f64)>,
    /// Empty context: target = the input's own topic, input left out.
    pub no_harm: Vec<Outcome>,
    /// Conjunctive against the whole store: target = every document of the
    /// target topic, input left out.
    pub store: Vec<Outcome>,
}

fn vectors<'a>(corpus: &'a Corpus, indices: &[usize]) -> Vec<&'a [f32]> {
    indices
        .iter()
        .map(|&index| corpus.vectors[index].as_slice())
        .collect()
}

/// Ranks the pool of `which` for every query, and every pool vector against
/// the rest with no context. Candidate vectors are computed here, per call.
pub fn evaluate(
    scorer: &dyn Scorer,
    corpus: &Corpus,
    task: &Task,
    which: Part,
    queries: &[Step],
) -> Scores {
    let pool = task.pool(which);
    let candidates: Vec<Vec<f32>> = pool
        .iter()
        .map(|&(index, _)| scorer.candidate(&corpus.vectors[index]))
        .collect();
    let store = task.store();
    let stored: Vec<Vec<f32>> = store
        .iter()
        .map(|&(index, _)| scorer.candidate(&corpus.vectors[index]))
        .collect();
    let mut scores = Scores::default();
    let mut hits = std::collections::BTreeMap::new();
    for query in queries {
        let context = vectors(corpus, &query.context);
        let probe = scorer.query(&corpus.vectors[query.input], &context);
        let wanted = |topic: usize| topic == task.rule[query.context_id][query.topic];
        let ranked = rank(&probe, &candidates, &pool, query.input, wanted);
        let found = ranked.expect("every target topic has held-out vectors");
        hits.entry(query.input)
            .or_insert_with(Vec::new)
            .push((found.hit, found.chance_hit));
        scores.conjunctive.push(found);
        let whole = rank(&probe, &stored, &store, query.input, wanted);
        scores
            .store
            .push(whole.expect("every target topic is stored"));
    }
    scores.pairs = pairs(&hits);
    scores.no_harm = no_harm(scorer, corpus, &candidates, &pool);
    scores
}

/// Scores `probe` against the pool (leaving out `exclude`) and judges it.
pub fn rank(
    probe: &[f32],
    candidates: &[Vec<f32>],
    pool: &[(usize, usize)],
    exclude: usize,
    wanted: impl Fn(usize) -> bool,
) -> Option<Outcome> {
    let kept = pool
        .iter()
        .zip(candidates)
        .filter(|((index, _), _)| *index != exclude);
    let (scores, target): (Vec<f32>, Vec<bool>) = kept
        .map(|(&(_, topic), candidate)| (cosine(probe, candidate), wanted(topic)))
        .unzip();
    outcome(&scores, &target)
}

/// Every pair of contexts for each input: both right, with independent ties.
fn pairs(hits: &std::collections::BTreeMap<usize, Vec<(f64, f64)>>) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for per_context in hits.values() {
        for (first, a) in per_context.iter().enumerate() {
            let rest = per_context[first + 1..].iter();
            out.extend(rest.map(|b| (a.0 * b.0, a.1 * b.1)));
        }
    }
    out
}

/// Each pool vector, probed alone, against the rest: its own topic wanted.
fn no_harm(
    scorer: &dyn Scorer,
    corpus: &Corpus,
    candidates: &[Vec<f32>],
    pool: &[(usize, usize)],
) -> Vec<Outcome> {
    let judge = |&(index, topic): &(usize, usize)| {
        let probe = scorer.alone(&corpus.vectors[index]);
        rank(&probe, candidates, pool, index, |other| other == topic)
    };
    pool.iter().filter_map(judge).collect()
}
