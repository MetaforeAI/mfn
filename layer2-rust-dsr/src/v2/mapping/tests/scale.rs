//! The readout is in the pool's space: scored by plain cosine against the
//! raw unit embeddings layer 1 holds, it is on the scale of the raw input's
//! own scores. Embedders share a large common direction (`embeddinggemma`:
//! mean pairwise cosine 0.32, the squared length of the mean 0.32), so the
//! pool here does too: every vector is `COMMON` times one fixed direction
//! plus a seeded random unit vector, normalised (mean pairwise cosine near
//! 0.4).
use super::{grown, member, sparse, vector, DIMENSIONS};
use crate::v2::mapping::{Codes, Event, Mapping, Stream};

const COMMON: f32 = 0.8;
/// Events of the light teaching: about as many as the live bench gives.
const LIGHT_EVENTS: usize = 60;

fn length(values: &[f32]) -> f32 {
    values.iter().map(|v| v * v).sum::<f32>().sqrt()
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    dot / (length(a) * length(b))
}

/// Seeded pool vectors sharing one common direction.
struct Pool {
    common: Vec<f32>,
    stream: Stream,
}

impl Pool {
    fn new(seed: u64) -> Self {
        let mut stream = Stream::new(seed, 0x5ca1e);
        let common = vector(&mut stream);
        Self { common, stream }
    }

    fn next(&mut self) -> Vec<f32> {
        let noise = vector(&mut self.stream);
        let mut values: Vec<f32> = noise
            .iter()
            .zip(&self.common)
            .map(|(&n, &c)| COMMON * c + n)
            .collect();
        let size = length(&values);
        values.iter_mut().for_each(|v| *v /= size);
        values
    }

    /// `events` events of pool vectors: input, two context items, two used.
    fn teach<M: Mapping>(&mut self, mapping: &mut M, events: usize) {
        for _ in 0..events {
            let [input, first, second, used_a, used_b] = [(); 5].map(|()| self.next());
            mapping.learn(&Event {
                input: &input,
                context: &[first.as_slice(), second.as_slice()],
                used: &[used_a.as_slice(), used_b.as_slice()],
            });
        }
    }
}

fn mean(values: &[f32]) -> f32 {
    values.iter().sum::<f32>() / values.len() as f32
}

fn spread(values: &[f32]) -> f32 {
    let centre = mean(values);
    let square: f32 = values.iter().map(|v| (v - centre) * (v - centre)).sum();
    (square / values.len() as f32).sqrt()
}

/// For inputs the mapping has learned nothing about (no context, fresh
/// vectors), the readout stays near the input: closer to x than the pool's
/// typical member is (mean pairwise cosine near 0.4). Returns the readouts'
/// mean and lowest cosine to their inputs and the pool's typical cosine.
/// The centred-space readout fails it: its cosine to x lacks the common
/// share. This pool's memories are unrelated, so few of its units rest on
/// 4 inputs: while units that fewer inputs shaped were published, grown
/// gave mean 0.645, lowest 0.564; with 4 inputs counted, mean 0.613,
/// lowest 0.448; since a unit is born only from 4 alike inputs, mean 0.501,
/// lowest 0.343 (sparse 0.674 and 0.581).
fn near_the_input<M: Mapping>(mut mapping: M) -> (f32, f32, f32) {
    let mut pool = Pool::new(31);
    pool.teach(&mut mapping, LIGHT_EVENTS);
    let concepts: Vec<Vec<f32>> = (0..8).map(|_| pool.next()).collect();
    let mut stream = Stream::new(31, 31);
    for turn in 0..48 {
        let seen = member(&concepts[turn % concepts.len()], &mut stream);
        mapping.learn(&Event {
            input: &seen,
            context: &[],
            used: &[],
        });
    }
    let inputs: Vec<_> = (0..40)
        .map(|turn| member(&concepts[turn % concepts.len()], &mut stream))
        .collect();
    let others: Vec<_> = (0..40).map(|_| pool.next()).collect();
    let own: Vec<f32> = inputs
        .iter()
        .map(|x| cosine(&mapping.readout(x, &[]).expect("checked"), x))
        .collect();
    let pairs: Vec<f32> = inputs
        .iter()
        .zip(&others)
        .map(|(x, v)| cosine(x, v))
        .collect();
    let (near, typical) = (mean(&own), mean(&pairs));
    let lowest = own.iter().copied().fold(f32::INFINITY, f32::min);
    println!("REPORT scale mean {near}, lowest {lowest}, pool {typical}");
    (near, lowest, typical)
}

/// Grown, on this pool of unrelated memories, holds few units: its readout
/// is nearer to x than the typical member on average, not for every x.
#[test]
fn a_lightly_taught_grown_readout_stays_near_the_input_on_average() {
    let (near, lowest, typical) = near_the_input(grown());
    let shown = format!("mean {near}, lowest {lowest}, pool {typical}");
    assert!(near > typical + 0.05, "{shown}");
}

#[test]
fn a_lightly_taught_sparse_readout_stays_near_the_input() {
    let (near, lowest, typical) = near_the_input(sparse());
    let shown = format!("mean {near}, lowest {lowest}, pool {typical}");
    assert!(near > 0.6 && near > typical + 0.15, "{shown}");
    assert!(lowest > typical, "{shown}");
}

/// Over a seeded pool, the scores cos(v, readout(x, [])) have the mean and
/// spread of the raw scores cos(v, x): the means within half the raw
/// spread (a larger shift would reorder a merge by score systematically),
/// the spreads within a factor of two.
fn on_the_raw_scale<M: Mapping>(mut mapping: M) {
    let mut pool = Pool::new(37);
    pool.teach(&mut mapping, LIGHT_EVENTS);
    let stored: Vec<Vec<f32>> = (0..60).map(|_| pool.next()).collect();
    let (mut raw, mut read) = (Vec::new(), Vec::new());
    for _ in 0..20 {
        let input = pool.next();
        let pattern = mapping.readout(&input, &[]).expect("checked");
        raw.extend(stored.iter().map(|v| cosine(v, &input)));
        read.extend(stored.iter().map(|v| cosine(v, &pattern)));
    }
    let (raw_mean, read_mean) = (mean(&raw), mean(&read));
    let (raw_spread, read_spread) = (spread(&raw), spread(&read));
    let shown = format!("raw {raw_mean}/{raw_spread}, readout {read_mean}/{read_spread}");
    assert!((read_mean - raw_mean).abs() < 0.5 * raw_spread, "{shown}");
    let ratio = read_spread / raw_spread;
    assert!((0.5..2.0).contains(&ratio), "{shown}");
}

/// Grown grows few units from this light teaching of unrelated memories
/// (a unit is born only from 4 alike inputs), so many inputs fire none: the
/// readout of such an input points at nothing, all zero, and has no scale
/// to compare (before, every unit was born at one input and the readout
/// was on the raw scale).
#[test]
fn a_grown_readout_of_an_input_that_fires_no_unit_points_at_nothing() {
    let mut mapping = grown();
    let mut pool = Pool::new(37);
    pool.teach(&mut mapping, LIGHT_EVENTS);
    let inputs: Vec<Vec<f32>> = (0..20).map(|_| pool.next()).collect();
    let silent: Vec<&Vec<f32>> = (inputs.iter())
        .filter(|x| mapping.code(x).expect("checked").is_empty())
        .collect();
    assert!(!silent.is_empty(), "{} units", mapping.size().units);
    for input in silent {
        let pattern = mapping.readout(input, &[]).expect("checked");
        assert_eq!(pattern, vec![0.0; DIMENSIONS]);
    }
}

/// A covered input's grown readout scores on the raw scale, input by input:
/// over a pool of members of seeded concepts that share the pool's common
/// direction, for every fresh member that fires a unit, the scores
/// cos(v, readout(x, [])) against stored members have their mean within
/// half the raw spread of the mean of cos(v, x), and their spread within a
/// factor of two of the raw spread.
#[test]
fn a_covered_inputs_grown_readout_scores_on_the_raw_scale_input_by_input() {
    let mut pool = Pool::new(39);
    let concepts: Vec<Vec<f32>> = (0..6).map(|_| pool.next()).collect();
    let mut stream = Stream::new(39, 39);
    let mut draw = |k: usize| member(&concepts[k % concepts.len()], &mut stream);
    let mut mapping = grown();
    for turn in 0..LIGHT_EVENTS * 2 {
        let (input, used) = (draw(turn), draw(turn + 1));
        mapping.learn(&Event {
            input: &input,
            context: &[],
            used: &[used.as_slice()],
        });
    }
    let stored: Vec<Vec<f32>> = (0..60).map(&mut draw).collect();
    let mut checked = 0;
    for turn in 0..20 {
        let input = draw(turn);
        if mapping.code(&input).expect("checked").is_empty() {
            continue;
        }
        checked += 1;
        let pattern = mapping.readout(&input, &[]).expect("checked");
        let raw: Vec<f32> = stored.iter().map(|v| cosine(v, &input)).collect();
        let read: Vec<f32> = stored.iter().map(|v| cosine(v, &pattern)).collect();
        let shown = format!(
            "raw {}/{}, readout {}/{}",
            mean(&raw),
            spread(&raw),
            mean(&read),
            spread(&read)
        );
        assert!(
            (mean(&read) - mean(&raw)).abs() < 0.5 * spread(&raw),
            "{shown}"
        );
        assert!(
            (0.5..2.0).contains(&(spread(&read) / spread(&raw))),
            "{shown}"
        );
    }
    assert!(checked >= 15, "{checked} of 20 inputs fire a unit");
}

#[test]
fn a_sparse_readout_scores_on_the_raw_scale() {
    on_the_raw_scale(sparse());
}

/// A mapping that has learned from nothing has no centre: its readout is
/// what it was (the grown one points nowhere; the sparse one is its random
/// columns rendered, unit length).
#[test]
fn an_untaught_readout_has_no_centre_to_add() {
    let zero = grown().readout(&[0.5; DIMENSIONS], &[]).expect("checked");
    assert_eq!(zero, vec![0.0; DIMENSIONS]);
    let mut stream = Stream::new(41, 41);
    let input = vector(&mut stream);
    let pattern = sparse().readout(&input, &[]).expect("checked");
    assert!((length(&pattern) - 1.0).abs() < 1e-5);
}
