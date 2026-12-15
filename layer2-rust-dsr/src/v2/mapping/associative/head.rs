//! Capacity-matched online bottlenecks. The only arm difference is a leaky
//! rectifier versus identity. Updates backpropagate target prediction error
//! through both matrices, using the output weights from before the update.
use super::super::math::{dot, norm, normalize};
use super::super::recent::SAME_INPUT;
use super::super::{Event, Stream};
use super::Mode;

pub(super) const HIDDEN: usize = 32;
const WIDTH: usize = 96;
const PROJECTION: u64 = 0x91ce_fb37_2da8_50e4;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Head {
    pub(super) updates: u64,
    pub(super) mean: Vec<f32>,
    pub(super) first: Vec<f32>,
    pub(super) output: Vec<f32>,
}

impl Head {
    pub(super) fn new(d: usize, seed: u64) -> Self {
        let p = (d / 2).clamp(1, WIDTH);
        let mut rng = Stream::new(seed, 0x6c32_6865_6164_7631);
        let scale = (3.0 / p as f32).sqrt();
        let first = (0..HIDDEN * (2 * p))
            .map(|_| rng.symmetric() * scale)
            .collect();
        Self {
            updates: 0,
            mean: vec![0.0; p],
            first,
            output: vec![0.0; p * HIDDEN],
        }
    }
}

impl Head {
    // Signed, balanced buckets: when d >= 2 every coordinate shares its
    // bucket with another coordinate. There is no full-rank copy of a cue.
    fn signs(seed: u64) -> impl Iterator<Item = f32> {
        let mut stream = Stream::new(seed, PROJECTION);
        std::iter::from_fn(move || {
            Some(if stream.next_u64() >> 63 == 0 {
                1.0
            } else {
                -1.0
            })
        })
    }

    fn sketch(&self, x: &[f32], seed: u64) -> Vec<f32> {
        let p = self.mean.len();
        let mut z = vec![0.0; p];
        for (i, (&v, sign)) in x.iter().zip(Self::signs(seed)).enumerate() {
            z[i % p] += sign * v;
        }
        normalize(&mut z);
        z
    }

    fn features(&self, cue: &[f32], context: &[&[f32]], seed: u64) -> Vec<f32> {
        let p = self.mean.len();
        let mut x = self.sketch(cue, seed);
        let mut c = vec![0.0; p];
        for item in context {
            for (v, z) in c.iter_mut().zip(self.sketch(item, seed)) {
                *v = *v * 0.5 + z;
            }
        }
        x.iter_mut().zip(&self.mean).for_each(|(v, m)| *v -= m);
        normalize(&mut x);
        normalize(&mut c);
        x.extend(c);
        x
    }
}

impl Head {
    fn forward(&self, x: &[f32], mode: Mode) -> (Vec<f32>, Vec<f32>) {
        let hidden: Vec<_> = self
            .first
            .chunks_exact(x.len())
            .map(|row| {
                let v = dot(row, x);
                if mode == Mode::Mlp && v < 0.0 {
                    v * 0.1
                } else {
                    v
                }
            })
            .collect();
        let result = self
            .output
            .as_chunks::<HIDDEN>()
            .0
            .iter()
            .map(|row| dot(row, &hidden))
            .collect();
        (hidden, result)
    }

    pub(super) fn predict(
        &self,
        cue: &[f32],
        context: &[&[f32]],
        seed: u64,
        mode: Mode,
    ) -> Option<(Vec<f32>, f64)> {
        if self.updates == 0 || cue.len() < 2 {
            return None;
        }
        let x = self.features(cue, context, seed);
        let (_, predicted) = self.forward(&x, mode);
        let magnitude = norm(&predicted);
        if magnitude < 0.08 {
            return None;
        }
        let p = self.mean.len();
        let mut result: Vec<_> = Self::signs(seed)
            .take(cue.len())
            .enumerate()
            .map(|(i, sign)| sign * predicted[i % p])
            .collect();
        normalize(&mut result);
        Some((result, f64::from(magnitude)))
    }
}

impl Head {
    pub(super) fn learn(&mut self, e: &Event, seed: u64, mode: Mode) {
        if e.input.len() < 2 {
            return;
        }
        let mut target = vec![0.0; self.mean.len()];
        let mut count = 0u32;
        for other in e
            .used
            .iter()
            .filter(|other| dot(other, e.input) < SAME_INPUT)
        {
            count += 1;
            for (v, z) in target.iter_mut().zip(self.sketch(other, seed)) {
                *v += z;
            }
        }
        if count == 0 {
            return;
        }
        target.iter_mut().for_each(|v| *v /= count as f32);
        let x = self.features(e.input, e.context, seed);
        let (h, predicted) = self.forward(&x, mode);
        let error: Vec<_> = target
            .iter()
            .zip(&self.mean)
            .zip(predicted)
            .map(|((&t, &m), y)| t - m - y)
            .collect();
        self.step(&x, &h, &error, mode);
        self.updates = self.updates.saturating_add(1);
        let rate = 1.0 / self.updates as f32;
        let cue = self.sketch(e.input, seed);
        for ((mean, t), c) in self.mean.iter_mut().zip(target).zip(cue) {
            *mean += rate * ((t + c) * 0.5 - *mean);
        }
    }
}

impl Head {
    fn step(&mut self, x: &[f32], h: &[f32], error: &[f32], mode: Mode) {
        let mut back = [0.0; HIDDEN];
        let rate = 0.35 / (0.5 + dot(h, h));
        for (row, &err) in self
            .output
            .as_chunks_mut::<HIDDEN>()
            .0
            .iter_mut()
            .zip(error)
        {
            for ((weight, b), &hidden) in row.iter_mut().zip(&mut back).zip(h) {
                *b += *weight * err;
                *weight = (*weight + rate * err * hidden).clamp(-2.0, 2.0);
            }
        }
        let rate = 0.12 / (0.5 + dot(x, x));
        for ((row, b), &v) in self.first.chunks_exact_mut(x.len()).zip(back).zip(h) {
            let deriv = if mode == Mode::Mlp && v < 0.0 {
                0.1
            } else {
                1.0
            };
            for (w, &activation) in row.iter_mut().zip(x) {
                *w = (*w + rate * deriv * b * activation).clamp(-2.0, 2.0);
            }
        }
    }
}
