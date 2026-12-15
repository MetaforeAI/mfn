//! Condition 4: a held-out item of P is carried, then `n` held-out items of
//! the loner topics (never co-used with anything else), then a neutral
//! input (another loner item). The pool is every held-out item of the
//! topics the sequence did not touch (Q and the other pairs' topics); Q is
//! wanted. The same prior inputs are also given with only the distractors
//! shuffled (P stays first: its age is unchanged), and with everything
//! shuffled (P moves, so its decay changes).
use super::arms::{carry_arms, Built};
use super::data::Corpus;
use super::rank::{judge, Sample, Tally};
use super::world::World;
use super::Part;
use mfn_layer2_dsr::v2::mapping::Stream;

const SEQUENCE_DOMAIN: u64 = u64::from_le_bytes(*b"rb-carry");
pub const STEPS: [usize; 4] = [1, 3, 10, 20];
/// Original order, distractors shuffled, everything shuffled.
pub const ORDERS: [&str; 3] = ["original", "distractors shuffled", "all shuffled"];

pub struct Sequence {
    pub source: usize,
    pub target: usize,
    /// The prior inputs in each of the three orders, oldest first.
    pub orders: [Vec<usize>; 3],
    pub neutral: usize,
}

fn draw(pool: &[usize], stream: &mut Stream) -> usize {
    pool[stream.below(pool.len())]
}

/// One sequence per held-out item of every paired topic, both directions.
pub fn sequences(world: &World, which: Part, steps: usize, seed: u64) -> Vec<Sequence> {
    let mut stream = Stream::new(seed ^ steps as u64, SEQUENCE_DOMAIN);
    let loners: Vec<usize> = world
        .loners
        .iter()
        .flat_map(|&topic| world.members(topic, which).iter().copied())
        .collect();
    let mut out = Vec::new();
    for query in super::relation::queries(world, which) {
        let distractors: Vec<usize> = (0..steps).map(|_| draw(&loners, &mut stream)).collect();
        let original: Vec<usize> = std::iter::once(query.input)
            .chain(distractors.clone())
            .collect();
        let mut tail = distractors;
        stream.shuffle(&mut tail);
        let shuffled_tail: Vec<usize> = std::iter::once(query.input).chain(tail).collect();
        let mut all = original.clone();
        stream.shuffle(&mut all);
        out.push(Sequence {
            source: query.source,
            target: query.target,
            orders: [original, shuffled_tail, all],
            neutral: draw(&loners, &mut stream),
        });
    }
    out
}

/// One arm's three orders at one `n`, and the per-sequence change of Q's
/// recall from the original order to each shuffled one.
#[derive(Default)]
pub struct Carried {
    pub orders: [Tally; 3],
    pub change: [Vec<f64>; 2],
}

/// Every sequence's sample in each of the three orders.
pub fn score(
    built: &Built,
    corpus: &Corpus,
    world: &World,
    which: Part,
    list: &[Sequence],
) -> [Vec<Sample>; 3] {
    let pool = world.pool(which);
    let mut out: [Vec<Sample>; 3] = Default::default();
    for sequence in list {
        let untouched = |topic: usize| topic != sequence.source && !world.loners.contains(&topic);
        let pool: Vec<(usize, usize)> = pool
            .iter()
            .copied()
            .filter(|&(_, t)| untouched(t))
            .collect();
        for (order, prior) in sequence.orders.iter().enumerate() {
            let probe = built.recall.recall(corpus, sequence.neutral, prior);
            let target = |topic: usize| topic == sequence.target;
            let foreign = |topic: usize| topic != sequence.target;
            let found = judge(&probe, &corpus.vectors, &pool, &[], target, foreign);
            out[order].push(found.expect("the partner has held-out items"));
        }
    }
    out
}

/// One arm's results per `n` in `STEPS`.
pub struct CarryResult {
    pub name: &'static str,
    pub role: &'static str,
    pub steps: Vec<Carried>,
}

fn fill(
    result: &mut CarryResult,
    built: &Built,
    corpus: &Corpus,
    world: &World,
    which: Part,
    seed: u64,
) {
    for (at, &steps) in STEPS.iter().enumerate() {
        let list = sequences(world, which, steps, seed);
        let [original, tail, all] = score(built, corpus, world, which, &list);
        let carried = &mut result.steps[at];
        for (slot, shuffled) in [&tail, &all].into_iter().enumerate() {
            let deltas = original
                .iter()
                .zip(shuffled)
                .map(|(a, b)| (a[0] - b[0]).abs());
            carried.change[slot].extend(deltas);
        }
        for (tally, samples) in carried.orders.iter_mut().zip([original, tail, all]) {
            tally.seeds.push(samples);
        }
    }
}

/// Every condition-4 arm on every seed, taught `per_pair` events per pair.
pub fn run(
    corpus: &Corpus,
    worlds: &[(u64, World)],
    which: Part,
    per_pair: usize,
) -> Vec<CarryResult> {
    let mut results: Vec<CarryResult> = Vec::new();
    for (seed, world) in worlds {
        let arms = carry_arms(corpus, &world.events(per_pair, *seed), *seed);
        for (index, built) in arms.iter().enumerate() {
            if results.len() <= index {
                let steps = STEPS.iter().map(|_| Carried::default()).collect();
                results.push(CarryResult {
                    name: built.name,
                    role: built.role,
                    steps,
                });
            }
            fill(&mut results[index], built, corpus, world, which, *seed);
        }
    }
    results
}
