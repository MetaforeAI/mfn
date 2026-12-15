//! Conditions 1 to 3: a held-out item of P is the input; every held-out
//! item of the split (the input left out) is ranked by cosine to the arm's
//! output; Q's held-out items are the targets, and the topics never co-used
//! with P (neither P nor Q) are the ones that must not be pulled.
use super::arms::{relation_arms, Cost};
use super::data::Corpus;
use super::rank::{judge, Sample, Tally};
use super::recall::Recall;
use super::world::World;
use super::Part;
use std::time::Instant;

/// A held-out input of topic `source`, whose partner `target` is wanted.
pub struct Query {
    pub input: usize,
    pub source: usize,
    pub target: usize,
}

/// Every held-out item of `which` of every paired topic, both directions.
pub fn queries(world: &World, which: Part) -> Vec<Query> {
    let mut out = Vec::new();
    for &(p, q) in &world.pairs {
        for (source, target) in [(p, q), (q, p)] {
            let inputs = world.members(source, which).iter();
            out.extend(inputs.map(|&input| Query {
                input,
                source,
                target,
            }));
        }
    }
    out
}

/// Every query's sample, and microseconds per recall.
pub fn samples(
    recall: &dyn Recall,
    corpus: &Corpus,
    world: &World,
    which: Part,
) -> (Vec<Sample>, f64) {
    let pool = world.pool(which);
    let queries = queries(world, which);
    let started = Instant::now();
    let probes: Vec<Vec<f32>> = queries
        .iter()
        .map(|query| recall.recall(corpus, query.input, &[]))
        .collect();
    let read_us = started.elapsed().as_secs_f64() * 1e6 / queries.len() as f64;
    let judged = queries.iter().zip(&probes).map(|(query, probe)| {
        let target = |topic: usize| topic == query.target;
        let foreign = |topic: usize| topic != query.source && topic != query.target;
        judge(
            probe,
            &corpus.vectors,
            &pool,
            &[query.input],
            target,
            foreign,
        )
    });
    let samples = judged.map(|found| found.expect("every partner has held-out items"));
    (samples.collect(), read_us)
}

/// One arm over every seed at one number of events per pair.
pub struct ArmResult {
    pub name: &'static str,
    pub role: &'static str,
    pub tally: Tally,
    pub costs: Vec<Cost>,
    pub read_us: Vec<f64>,
}

/// Every arm on every seed, taught `per_pair` events per pair.
pub fn run(
    corpus: &Corpus,
    worlds: &[(u64, World)],
    which: Part,
    per_pair: usize,
) -> Vec<ArmResult> {
    let mut results: Vec<ArmResult> = Vec::new();
    for (seed, world) in worlds {
        let events = world.events(per_pair, *seed);
        let arms = relation_arms(corpus, world, &events, *seed);
        for (index, built) in arms.iter().enumerate() {
            if results.len() <= index {
                results.push(ArmResult {
                    name: built.name,
                    role: built.role,
                    tally: Tally::default(),
                    costs: Vec::new(),
                    read_us: Vec::new(),
                });
            }
            let (found, read_us) = samples(built.recall.as_ref(), corpus, world, which);
            let result = &mut results[index];
            result.tally.seeds.push(found);
            result.costs.extend(built.cost.clone());
            result.read_us.push(read_us);
        }
    }
    results
}
