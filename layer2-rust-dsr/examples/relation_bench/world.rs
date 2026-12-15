//! One seed's world: the topics (seeded balanced k-means clusters), their
//! learn / tune / test splits, the far topic pairs (P, Q) that are co-used
//! and the loner topics that are co-used only with themselves; the learning
//! streams and the held-out queries.
use super::data::{clusters, splits, Corpus, Split};
use super::Part;
use anyhow::{bail, Result};
use mfn_layer2_dsr::v2::mapping::Stream;

const PAIR_DOMAIN: u64 = u64::from_le_bytes(*b"rb-pairs");
const EVENT_DOMAIN: u64 = u64::from_le_bytes(*b"rb-event");
const SHUFFLE_DOMAIN: u64 = u64::from_le_bytes(*b"rb-shufl");
pub const TOPICS: usize = 8;
pub const PAIRS: usize = 3;
/// A partner Q is never among P's this many nearest topics (and the other
/// way round): plain cosine from P cannot find Q.
pub const NEAREST_EXCLUDED: usize = 3;
/// Co-use events of one pair arrive in runs of this many (a theme that
/// persists for a while); loner events arrive one at a time.
pub const RUN: usize = 4;

/// One learning event as corpus indices: the input and what was used with it.
#[derive(Debug, Clone)]
pub struct Use {
    pub input: usize,
    pub used: Vec<usize>,
}

pub struct World {
    pub splits: Vec<Split>,
    /// (P, Q): co-used, both ways.
    pub pairs: Vec<(usize, usize)>,
    /// Topics only ever co-used with themselves.
    pub loners: Vec<usize>,
}

fn part(split: &Split, which: Part) -> &[usize] {
    match which {
        Part::Learn => &split.learn,
        Part::Tune => &split.tune,
        Part::Test => &split.test,
    }
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (norm(a) * norm(b)).max(f32::MIN_POSITIVE)
}

/// Each topic's learn-split mean, minus the mean of those means.
fn centroids(corpus: &Corpus, splits: &[Split]) -> Vec<Vec<f32>> {
    let mean_of = |indices: &[usize]| {
        let mut mean = vec![0.0f32; corpus.dimensions];
        for &index in indices {
            let vector = &corpus.vectors[index];
            mean.iter_mut().zip(vector).for_each(|(m, v)| *m += v);
        }
        mean
    };
    let raw: Vec<Vec<f32>> = splits.iter().map(|s| mean_of(&s.learn)).collect();
    let mut centre = vec![0.0f32; corpus.dimensions];
    for vector in &raw {
        centre.iter_mut().zip(vector).for_each(|(c, v)| *c += v);
    }
    let shift = |v: &Vec<f32>| -> Vec<f32> {
        let pairs = v.iter().zip(&centre);
        pairs.map(|(x, c)| x - c / TOPICS as f32).collect()
    };
    raw.iter().map(shift).collect()
}

/// Every topic's `NEAREST_EXCLUDED` nearest other topics.
fn neighbours(centroids: &[Vec<f32>]) -> Vec<Vec<usize>> {
    let near = |topic: usize| {
        let mut others: Vec<usize> = (0..TOPICS).filter(|&t| t != topic).collect();
        let closeness = |t: &usize| cosine(&centroids[topic], &centroids[*t]);
        others.sort_by(|a, b| closeness(b).total_cmp(&closeness(a)).then(a.cmp(b)));
        others.truncate(NEAREST_EXCLUDED);
        others
    };
    (0..TOPICS).map(near).collect()
}

impl World {
    /// A seeded topic order whose first `2 * PAIRS` topics pair up far
    /// apart; the rest are loners.
    pub fn new(corpus: &Corpus, seed: u64) -> Result<Self> {
        let splits = splits(&clusters(corpus, TOPICS, seed), seed);
        let near = neighbours(&centroids(corpus, &splits));
        let mut stream = Stream::new(seed, PAIR_DOMAIN);
        for _ in 0..10_000 {
            let mut order: Vec<usize> = (0..TOPICS).collect();
            stream.shuffle(&mut order);
            let pairs: Vec<(usize, usize)> = (0..PAIRS)
                .map(|i| (order[2 * i], order[2 * i + 1]))
                .collect();
            let far = |&(p, q): &(usize, usize)| !near[p].contains(&q) && !near[q].contains(&p);
            if pairs.iter().all(far) {
                let loners = order[2 * PAIRS..].to_vec();
                return Ok(Self {
                    splits,
                    pairs,
                    loners,
                });
            }
        }
        bail!("seed {seed}: no pairing keeps every partner far")
    }

    pub fn members(&self, topic: usize, which: Part) -> &[usize] {
        part(&self.splits[topic], which)
    }

    /// Every held-out vector of `which`, with its topic.
    pub fn pool(&self, which: Part) -> Vec<(usize, usize)> {
        let topic = |t: usize| self.members(t, which).iter().map(move |&i| (i, t));
        (0..TOPICS).flat_map(topic).collect()
    }
}

fn draw(pool: &[usize], stream: &mut Stream) -> usize {
    pool[stream.below(pool.len())]
}

impl World {
    /// `per_pair` co-use events for every pair (alternating which side is
    /// the input, in runs of `RUN`) and as many self co-use events for every
    /// loner (one at a time), all from the learn split, runs shuffled.
    pub fn events(&self, per_pair: usize, seed: u64) -> Vec<Use> {
        let mut stream = Stream::new(seed ^ per_pair as u64, EVENT_DOMAIN);
        let mut runs: Vec<Vec<Use>> = Vec::new();
        for &(p, q) in &self.pairs {
            let uses: Vec<Use> = (0..per_pair)
                .map(|j| {
                    let (a, b) = if j % 2 == 0 { (p, q) } else { (q, p) };
                    let input = draw(self.members(a, Part::Learn), &mut stream);
                    let used = vec![draw(self.members(b, Part::Learn), &mut stream)];
                    Use { input, used }
                })
                .collect();
            runs.extend(uses.chunks(RUN).map(<[Use]>::to_vec));
        }
        for &loner in &self.loners {
            for _ in 0..per_pair {
                runs.push(vec![self.loner_use(loner, &mut stream)]);
            }
        }
        stream.shuffle(&mut runs);
        runs.concat()
    }

    fn loner_use(&self, loner: usize, stream: &mut Stream) -> Use {
        let pool = self.members(loner, Part::Learn);
        let input = draw(pool, stream);
        let others: Vec<usize> = pool.iter().copied().filter(|&i| i != input).collect();
        Use {
            input,
            used: vec![draw(&others, stream)],
        }
    }
}

impl World {
    /// The same events with every used item replaced by a learn item of a
    /// uniformly drawn topic: same inputs, count and order, no relation.
    pub fn shuffled(&self, events: &[Use], seed: u64) -> Vec<Use> {
        let mut stream = Stream::new(seed, SHUFFLE_DOMAIN);
        let replace = |event: &Use, stream: &mut Stream| {
            let used = event.used.iter().map(|_| {
                let topic = stream.below(TOPICS);
                draw(self.members(topic, Part::Learn), stream)
            });
            let used = used.collect::<Vec<_>>();
            Use {
                input: event.input,
                used,
            }
        };
        events.iter().map(|e| replace(e, &mut stream)).collect()
    }
}
