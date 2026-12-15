//! The traffic the second review drove layer 2 with, seeded: unrelated
//! memories, concept clusters with isolated memories among them, three near
//! memories among others, a founder then four copies of another memory, use
//! events with context, and one memory arriving again and again. Every
//! memory arrives as the engine sends it (input, up to three used) except
//! in the use events.
use super::vector;
use crate::v2::mapping::{Event, Mapping, Stream};

pub(super) fn unit(mut values: Vec<f32>) -> Vec<f32> {
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter_mut().for_each(|v| *v /= length);
    values
}

/// `base` plus `noise` times a seeded unit vector, at unit length.
pub(super) fn near(base: &[f32], noise: f32, stream: &mut Stream) -> Vec<f32> {
    let offset = vector(stream);
    unit(
        base.iter()
            .zip(&offset)
            .map(|(b, n)| b + noise * n)
            .collect(),
    )
}

/// One learn: indices into `Taught::vectors`.
pub(super) struct Learn {
    input: usize,
    used: Vec<usize>,
    context: Vec<usize>,
}

/// Vectors and the learns that teach them, in order.
pub(super) struct Taught {
    pub(super) vectors: Vec<Vec<f32>>,
    pub(super) learns: Vec<Learn>,
}

impl Taught {
    /// Each index of `order` arrives as the engine sends it.
    pub(super) fn engine(vectors: Vec<Vec<f32>>, order: &[usize]) -> Self {
        let learns = (order.iter().enumerate())
            .map(|(k, &input)| Learn {
                input,
                used: order[k.saturating_sub(3)..k].to_vec(),
                context: Vec::new(),
            })
            .collect();
        Self { vectors, learns }
    }

    pub(super) fn teach<M: Mapping>(&self, mapping: &mut M, at: usize) {
        let learn = &self.learns[at];
        let of = |indices: &[usize]| -> Vec<&[f32]> {
            indices
                .iter()
                .map(|&i| self.vectors[i].as_slice())
                .collect()
        };
        mapping.learn(&Event {
            input: &self.vectors[learn.input],
            context: &of(&learn.context),
            used: &of(&learn.used),
        });
    }

    /// Every vector taught by the learns up to `at`, in the order taught.
    pub(super) fn seen(&self, at: usize) -> Vec<&[f32]> {
        let each = self.learns[..=at].iter().flat_map(|learn| {
            let rest = learn.used.iter().chain(&learn.context).copied();
            std::iter::once(learn.input).chain(rest)
        });
        each.map(|i| self.vectors[i].as_slice()).collect()
    }
}

fn shuffle(order: &mut [usize], stream: &mut Stream) {
    for i in (1..order.len()).rev() {
        order.swap(i, stream.below(i + 1));
    }
}

/// Thirty unrelated memories.
pub(super) fn far(seed: u64) -> Taught {
    let mut stream = Stream::new(seed, 1);
    let vectors: Vec<_> = (0..30).map(|_| vector(&mut stream)).collect();
    Taught::engine(vectors, &(0..30).collect::<Vec<_>>())
}

/// Four concepts of four members (`noise` from their centre) and three
/// isolated memories, shuffled.
pub(super) fn clusters(seed: u64, noise: f32) -> Taught {
    let mut stream = Stream::new(seed, 2);
    let centres: Vec<_> = (0..4).map(|_| vector(&mut stream)).collect();
    let mut vectors = Vec::new();
    for centre in &centres {
        (0..4).for_each(|_| vectors.push(near(centre, noise, &mut stream)));
    }
    (0..3).for_each(|_| vectors.push(vector(&mut stream)));
    let mut order: Vec<usize> = (0..vectors.len()).collect();
    shuffle(&mut order, &mut stream);
    Taught::engine(vectors, &order)
}

/// Three near memories (pairwise about 0.9 to 0.98) among `others`.
pub(super) fn near_three(seed: u64, others: usize) -> Taught {
    let mut stream = Stream::new(seed, 3);
    let base = vector(&mut stream);
    let mut vectors: Vec<_> = (0..3).map(|_| near(&base, 0.15, &mut stream)).collect();
    (0..others).for_each(|_| vectors.push(vector(&mut stream)));
    let mut order: Vec<usize> = (0..vectors.len()).collect();
    shuffle(&mut order, &mut stream);
    Taught::engine(vectors, &order)
}

/// A founder, then four copies (cosine about 0.9998 to one another) of a
/// memory at `founder_cos` to the founder, then four unrelated memories.
pub(super) fn copies(seed: u64, founder_cos: f32) -> Taught {
    let mut stream = Stream::new(seed, 4);
    let founder = vector(&mut stream);
    let other = vector(&mut stream);
    let rest = (1.0 - founder_cos * founder_cos).sqrt();
    let along = founder
        .iter()
        .zip(&other)
        .map(|(f, o)| founder_cos * f + rest * o);
    let target = unit(along.collect());
    let mut vectors = vec![founder];
    (0..4).for_each(|_| vectors.push(near(&target, 0.02, &mut stream)));
    (0..4).for_each(|_| vectors.push(vector(&mut stream)));
    Taught::engine(vectors, &(0..9).collect::<Vec<_>>())
}

/// Forty use events over fourteen memories, with context.
pub(super) fn uses(seed: u64) -> Taught {
    let mut stream = Stream::new(seed, 5);
    let vectors: Vec<_> = (0..14).map(|_| vector(&mut stream)).collect();
    let mut learns = Vec::new();
    for _ in 0..40 {
        let input = stream.below(14);
        let used = (0..1 + stream.below(3)).map(|_| stream.below(14)).collect();
        let context = (0..stream.below(3)).map(|_| stream.below(14)).collect();
        learns.push(Learn {
            input,
            used,
            context,
        });
    }
    Taught { vectors, learns }
}

/// One memory arriving every other time among seven others.
pub(super) fn again(seed: u64) -> Taught {
    let mut stream = Stream::new(seed, 6);
    let vectors: Vec<_> = (0..8).map(|_| vector(&mut stream)).collect();
    let order: Vec<usize> = (0..20).flat_map(|round| [0, 1 + round % 7]).collect();
    Taught::engine(vectors, &order)
}

/// 150 arrivals of unrelated memories, one of them (index 0) arriving
/// again every `every`-th time (never when `every` is 0).
pub(super) fn keeps_arriving(every: usize) -> Taught {
    let mut stream = Stream::new(77, 77);
    let mut vectors = vec![vector(&mut stream)];
    let mut order = Vec::new();
    for k in 0..150usize {
        if every > 0 && k % every == 0 {
            order.push(0);
        } else {
            vectors.push(vector(&mut stream));
            order.push(vectors.len() - 1);
        }
    }
    Taught::engine(vectors, &order)
}
