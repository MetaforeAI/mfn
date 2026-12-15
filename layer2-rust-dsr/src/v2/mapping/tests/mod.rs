//! Tests for the layer 2 mappings, run on both variants through the trait.
mod coarrival;
mod config;
mod directions;
mod gathered;
mod gravity;
mod growth;
mod identity;
mod learning_control;
mod one_input;
mod provisional;
mod published;
mod qualified_audit;
mod reading;
mod readout;
mod relation;
mod repetition;
mod rows;
mod scale;
mod state;
mod taught;
mod traffic;
mod waiting;

use super::grown::{Grown, GrownConfig};
use super::sparse::{Sparse, SparseConfig};
use super::{Event, Mapping, Stream};

pub(super) const DIMENSIONS: usize = 64;
const TEST_DOMAIN: u64 = u64::from_le_bytes(*b"l2m-test");

pub(super) fn grown() -> Grown {
    Grown::new(GrownConfig::for_dimensions(DIMENSIONS), 7).expect("a valid configuration")
}

pub(super) fn sparse() -> Sparse {
    let config = SparseConfig {
        units: 48,
        ..SparseConfig::for_dimensions(DIMENSIONS)
    };
    Sparse::new(config, 7).expect("a valid configuration")
}

/// A seeded random unit vector.
pub(super) fn vector(stream: &mut Stream) -> Vec<f32> {
    let mut values: Vec<f32> = (0..DIMENSIONS).map(|_| stream.symmetric()).collect();
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter_mut().for_each(|v| *v /= length);
    values
}

/// `centre` plus a little seeded noise, at unit length: one member of a
/// concept. Members of one concept are distinct inputs in one place.
pub(super) fn member(centre: &[f32], stream: &mut Stream) -> Vec<f32> {
    let noise = vector(stream);
    let mut values: Vec<f32> = centre
        .iter()
        .zip(&noise)
        .map(|(c, n)| c + 0.3 * n)
        .collect();
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter_mut().for_each(|v| *v /= length);
    values
}

/// Concepts the seeded events draw their embeddings from: a unit is born
/// only where at least `PUBLISH_AFTER` inputs agree, so embeddings drawn
/// from nowhere in particular would grow none.
const EVENT_CONCEPTS: usize = 8;

/// `count` seeded events (input, two context items, two used), each
/// embedding a member of one of `EVENT_CONCEPTS` seeded concepts.
pub(super) struct Events {
    vectors: Vec<Vec<f32>>,
}

impl Events {
    pub(super) fn new(count: usize, seed: u64) -> Self {
        let mut stream = Stream::new(seed, TEST_DOMAIN);
        let centres: Vec<Vec<f32>> = (0..EVENT_CONCEPTS).map(|_| vector(&mut stream)).collect();
        let vectors = (0..count * 5)
            .map(|_| {
                let concept = stream.below(EVENT_CONCEPTS);
                member(&centres[concept], &mut stream)
            })
            .collect();
        Self { vectors }
    }

    /// Feeds every event to `mapping`, in order.
    pub(super) fn teach<M: Mapping>(&self, mapping: &mut M) {
        for group in self.vectors.chunks(5) {
            let context = [group[1].as_slice(), group[2].as_slice()];
            let used = [group[3].as_slice(), group[4].as_slice()];
            mapping.learn(&Event {
                input: &group[0],
                context: &context,
                used: &used,
            });
        }
    }
}

/// The f32 bit patterns, so comparisons are exact.
pub(super) fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|v| v.to_bits()).collect()
}
