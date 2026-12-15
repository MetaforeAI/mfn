//! What each arm hands upward beside the direct recall: one vector in the
//! pool's space for an input after some prior inputs (oldest first), ranked
//! by plain cosine against the raw held-out embeddings.
use super::data::Corpus;
use super::rank::cosine;
use super::world::Use;
use mfn_layer2_dsr::v2::mapping::{Event, Mapping};
use std::collections::BTreeMap;
use std::time::Instant;

pub trait Recall {
    fn recall(&self, corpus: &Corpus, input: usize, prior: &[usize]) -> Vec<f32>;
}

fn vectors<'a>(corpus: &'a Corpus, indices: &[usize]) -> Vec<&'a [f32]> {
    indices
        .iter()
        .map(|&i| corpus.vectors[i].as_slice())
        .collect()
}

/// Teaches `mapping` every event (no context: co-use only); microseconds
/// per learn.
pub fn teach<M: Mapping>(mapping: &mut M, corpus: &Corpus, events: &[Use]) -> f64 {
    let started = Instant::now();
    for event in events {
        let used = vectors(corpus, &event.used);
        mapping.learn(&Event {
            input: &corpus.vectors[event.input],
            context: &[],
            used: &used,
        });
    }
    started.elapsed().as_secs_f64() * 1e6 / events.len().max(1) as f64
}

/// Plain cosine from the input: the direct recall itself.
pub struct Cosine;

impl Recall for Cosine {
    fn recall(&self, corpus: &Corpus, input: usize, _: &[usize]) -> Vec<f32> {
        corpus.vectors[input].clone()
    }
}

/// A mapping's readout, the prior inputs as its context.
pub struct Readout<M: Mapping>(pub M);

impl<M: Mapping> Recall for Readout<M> {
    fn recall(&self, corpus: &Corpus, input: usize, prior: &[usize]) -> Vec<f32> {
        let context = vectors(corpus, prior);
        let pattern = self.0.readout(&corpus.vectors[input], &context);
        pattern.expect("bench embeddings are checked on load")
    }
}

/// The same trained mapping, restricted to the last `WINDOW` prior inputs.
pub struct Window(pub std::rc::Rc<dyn Recall>);

pub const WINDOW: usize = 3;

impl Recall for Window {
    fn recall(&self, corpus: &Corpus, input: usize, prior: &[usize]) -> Vec<f32> {
        let start = prior.len().saturating_sub(WINDOW);
        self.0.recall(corpus, input, &prior[start..])
    }
}

/// Item-level Hebbian edges between the specific items co-used in an event
/// (a memory-to-memory association layer): keyed by item, so a held-out
/// item has none. With `nearest`, an unknown item borrows the edges of the
/// nearest item that has some (a reference, not a control: it stores items).
pub struct ItemEdges {
    edges: BTreeMap<usize, BTreeMap<usize, u32>>,
    nearest: bool,
}

impl ItemEdges {
    pub fn new(events: &[Use], nearest: bool) -> Self {
        let mut edges: BTreeMap<usize, BTreeMap<usize, u32>> = BTreeMap::new();
        for event in events {
            for &used in &event.used {
                *edges
                    .entry(event.input)
                    .or_default()
                    .entry(used)
                    .or_default() += 1;
                *edges
                    .entry(used)
                    .or_default()
                    .entry(event.input)
                    .or_default() += 1;
            }
        }
        Self { edges, nearest }
    }

    fn known(&self, corpus: &Corpus, input: usize) -> Option<usize> {
        if self.edges.contains_key(&input) {
            return Some(input);
        }
        let closeness = |item: &usize| cosine(&corpus.vectors[input], &corpus.vectors[*item]);
        let best = self
            .edges
            .keys()
            .max_by(|a, b| closeness(a).total_cmp(&closeness(b)));
        best.copied().filter(|_| self.nearest)
    }
}

impl Recall for ItemEdges {
    fn recall(&self, corpus: &Corpus, input: usize, _: &[usize]) -> Vec<f32> {
        let mut out = vec![0.0f32; corpus.dimensions];
        let Some(item) = self.known(corpus, input) else {
            return out;
        };
        for (&partner, &count) in &self.edges[&item] {
            let vector = &corpus.vectors[partner];
            out.iter_mut()
                .zip(vector)
                .for_each(|(o, &v)| *o += count as f32 * v);
        }
        out
    }
}
