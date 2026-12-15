//! Seeded traffic of every shape a mapping is taught: memories arriving as
//! the engine sends them (input, up to three used before it), use events
//! (an input of one concept, used items of another), isolated memories
//! among clustered ones, one memory arriving again and again, and tiny
//! variants of one memory. Each embedding learned is kept with the memory
//! it is: a variant of a memory is that memory.
use super::{member, vector, DIMENSIONS};
use crate::v2::mapping::{Event, Mapping, Stream};

const DOMAIN: u64 = u64::from_le_bytes(*b"l2m-traf");

/// One learn: an index into `Traffic::seen` for the input and each used.
pub(super) struct Learn {
    input: usize,
    used: Vec<usize>,
}

/// The embeddings learned (with the memory each is) and the learns, in
/// order.
#[derive(Default)]
pub(super) struct Traffic {
    pub(super) seen: Vec<(Vec<f32>, usize)>,
    pub(super) learns: Vec<Learn>,
    /// The shapes, in order, with the learn each began at.
    pub(super) shapes: Vec<(&'static str, usize)>,
    memories: usize,
    recent: Vec<usize>,
}

impl Traffic {
    /// A new memory with this embedding.
    fn memory(&mut self, embedding: Vec<f32>) -> usize {
        self.memories += 1;
        self.seen.push((embedding, self.memories));
        self.seen.len() - 1
    }

    /// Embedding `index` arrives as the engine sends it: the input, the
    /// (at most three) arrivals before it as used.
    fn arrive(&mut self, index: usize) {
        let used = self.recent.clone();
        self.learns.push(Learn { input: index, used });
        self.recent.push(index);
        if self.recent.len() > 3 {
            self.recent.remove(0);
        }
    }

    /// Every embedding taught by the learns up to `at`, in the order taught.
    pub(super) fn taught(&self, at: usize) -> Vec<&[f32]> {
        let each = (self.learns[..=at].iter())
            .flat_map(|learn| std::iter::once(learn.input).chain(learn.used.iter().copied()));
        each.map(|i| self.seen[i].0.as_slice()).collect()
    }

    /// Teaches learn `at` to `mapping`.
    pub(super) fn teach<M: Mapping>(&self, mapping: &mut M, at: usize) {
        let learn = &self.learns[at];
        let used: Vec<&[f32]> = learn
            .used
            .iter()
            .map(|&u| self.seen[u].0.as_slice())
            .collect();
        mapping.learn(&Event {
            input: &self.seen[learn.input].0,
            context: &[],
            used: &used,
        });
    }
}

/// `embedding` with the lowest bit of a few values flipped, or moved by
/// `scale` of seeded noise when `scale` is above zero, at unit length.
fn variant(embedding: &[f32], scale: f32, stream: &mut Stream) -> Vec<f32> {
    let mut out = embedding.to_vec();
    if scale > 0.0 {
        let noise = vector(stream);
        out.iter_mut()
            .zip(&noise)
            .for_each(|(v, n)| *v += scale * n);
        let length = out.iter().map(|v| v * v).sum::<f32>().sqrt();
        out.iter_mut().for_each(|v| *v /= length);
        return out;
    }
    for _ in 0..1 + stream.below(3) {
        let at = stream.below(DIMENSIONS);
        out[at] = f32::from_bits(out[at].to_bits() ^ 1);
    }
    out
}

impl Traffic {
    fn arrivals(&mut self, stream: &mut Stream, concepts: &[Vec<f32>], isolated: bool) {
        for _ in 0..4 + stream.below(12) {
            let concept = &concepts[stream.below(concepts.len())];
            let fresh = if isolated && stream.below(6) == 0 {
                vector(stream)
            } else {
                member(concept, stream)
            };
            let index = self.memory(fresh);
            self.arrive(index);
        }
    }

    fn unrelated(&mut self, stream: &mut Stream) {
        for _ in 0..2 + stream.below(8) {
            let index = self.memory(vector(stream));
            self.arrive(index);
        }
    }

    fn uses(&mut self, stream: &mut Stream, concepts: &[Vec<f32>]) {
        let p = stream.below(concepts.len());
        let q = (p + 1 + stream.below(concepts.len() - 1)) % concepts.len();
        for _ in 0..2 + stream.below(10) {
            let input = self.memory(member(&concepts[p], stream));
            let count = 1 + stream.below(3);
            let used = (0..count)
                .map(|_| member(&concepts[q], stream))
                .collect::<Vec<_>>();
            let used = used.into_iter().map(|u| self.memory(u)).collect();
            self.learns.push(Learn { input, used });
        }
    }
}

impl Traffic {
    /// One memory (an old one or a new unrelated one) arrives again and
    /// again, the same embedding each time.
    fn repeats(&mut self, stream: &mut Stream) {
        let index = if self.seen.is_empty() || stream.below(2) == 0 {
            self.memory(vector(stream))
        } else {
            stream.below(self.seen.len())
        };
        for _ in 0..3 + stream.below(12) {
            self.arrive(index);
        }
    }

    /// Variants of one memory: the lowest bits changed, or noise at most
    /// 1e-3 of its length.
    fn variants(&mut self, stream: &mut Stream) {
        let first = self.memory(vector(stream));
        self.arrive(first);
        let (embedding, memory) = self.seen[first].clone();
        for _ in 0..3 + stream.below(6) {
            let scale = [0.0, 1e-4, 1e-3][stream.below(3)];
            self.seen.push((variant(&embedding, scale, stream), memory));
            self.arrive(self.seen.len() - 1);
        }
    }
}

/// Seeded traffic: 2 to 5 concepts, then 4 to 9 parts of random shapes.
pub(super) fn traffic(seed: u64) -> Traffic {
    let mut stream = Stream::new(seed, DOMAIN);
    let concepts: Vec<Vec<f32>> = (0..2 + stream.below(4))
        .map(|_| vector(&mut stream))
        .collect();
    let mut traffic = Traffic::default();
    for _ in 0..4 + stream.below(6) {
        let shape = stream.below(6);
        let names = [
            "arrivals",
            "isolated",
            "unrelated",
            "uses",
            "repeats",
            "variants",
        ];
        traffic.shapes.push((names[shape], traffic.learns.len()));
        match shape {
            0 => traffic.arrivals(&mut stream, &concepts, false),
            1 => traffic.arrivals(&mut stream, &concepts, true),
            2 => traffic.unrelated(&mut stream),
            3 => traffic.uses(&mut stream, &concepts),
            4 => traffic.repeats(&mut stream),
            _ => traffic.variants(&mut stream),
        }
    }
    traffic
}
