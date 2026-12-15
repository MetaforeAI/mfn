//! What a mapping remembers of its recent inputs, in memory only: the
//! directions of its last [`RECENT_INPUTS`] distinct inputs. Never
//! journalled, checkpointed, read or answered; a restart drops it.
//!
//! It tells a new input from one already there. Two inputs at cosine
//! [`SAME_INPUT`] or closer are one input (an edit or a paste of one text)
//! and share one fingerprint. The centre counts an input once for as long
//! as it is remembered; a unit or a column counts it once per publication
//! (an input already among what moved it since it was last published
//! neither moves it nor gains a share). So a memory that keeps arriving, or
//! four copies of one memory, are one input.
//!
//! It also guards what is published: a vector derived from embeddings is
//! published only if its direction, as it would be served, is not within
//! cosine [`CLOSE`] of a remembered input unless at least `PUBLISH_AFTER`
//! of them lie within [`CLOSE_SPREAD`] of that closeness.
use super::math::{dot, norm, Centre};
use super::provisional::PUBLISH_AFTER;
use std::collections::VecDeque;

/// Two inputs at this cosine or closer are one input.
pub const SAME_INPUT: f32 = 0.99;
/// How many distinct inputs a mapping remembers.
pub const RECENT_INPUTS: usize = 64;
/// A published direction at more than this cosine to an input needs
/// company: other inputs about as close.
pub const CLOSE: f32 = 0.9;
/// How much less close an input may be and still count as company.
pub const CLOSE_SPREAD: f32 = 0.1;

/// The directions of the last distinct inputs, oldest first, each with
/// the fingerprint that stands for it and its copies.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Recent {
    inputs: VecDeque<(Vec<f32>, u64)>,
}

/// What [`Recent::admit`] makes of an input: the fingerprint that stands
/// for it (a copy's is the remembered input's), and whether it is new.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Admitted {
    pub(crate) print: u64,
    pub(crate) new: bool,
}

impl Recent {
    /// `input` (unit length) is new unless it is within [`SAME_INPUT`] of a
    /// remembered input. A new input is remembered under `print` (the
    /// oldest forgotten past [`RECENT_INPUTS`]); a repeat or a copy becomes
    /// the most recent and is told by the remembered input's fingerprint.
    pub(crate) fn admit(&mut self, input: &[f32], print: u64) -> Admitted {
        let same = (self.inputs.iter()).position(|(seen, _)| dot(seen, input) >= SAME_INPUT);
        if let Some(seen) = same.and_then(|at| self.inputs.remove(at)) {
            let print = seen.1;
            self.inputs.push_back(seen);
            return Admitted { print, new: false };
        }
        self.inputs.push_back((input.to_vec(), print));
        if self.inputs.len() > RECENT_INPUTS {
            self.inputs.pop_front();
        }
        Admitted { print, new: true }
    }
}

impl Recent {
    /// Whether `direction` may be published: not within [`CLOSE`] of a
    /// remembered input, or with at least `PUBLISH_AFTER` of them within
    /// [`CLOSE_SPREAD`] of its closeness to the nearest. A zero direction
    /// points at nothing and may be.
    pub(crate) fn apart(&self, direction: &[f32]) -> bool {
        let length = norm(direction);
        if length == 0.0 {
            return true;
        }
        let cosines: Vec<f32> = (self.inputs.iter())
            .map(|(seen, _)| dot(direction, seen) / length)
            .collect();
        let nearest = cosines.iter().copied().fold(f32::MIN, f32::max);
        if nearest <= CLOSE {
            return true;
        }
        let company = cosines.iter().filter(|&&c| c >= nearest - CLOSE_SPREAD);
        company.count() >= PUBLISH_AFTER
    }

    /// Whether `candidate` may be published as the centre: its mean, and
    /// every published direction it would render, are apart.
    pub(crate) fn centre_apart<'a>(
        &self,
        candidate: &Centre,
        shown: impl Iterator<Item = &'a [f32]>,
    ) -> bool {
        let mut rendered = shown.map(|direction| candidate.render(direction.to_vec()));
        self.apart(&candidate.mean) && rendered.all(|direction| self.apart(&direction))
    }

    /// How many inputs are remembered.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inputs.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{Admitted, Recent, CLOSE, RECENT_INPUTS};

    fn axis(at: usize, dimensions: usize) -> Vec<f32> {
        let mut out = vec![0.0; dimensions];
        out[at] = 1.0;
        out
    }

    #[test]
    fn a_repeat_or_a_copy_is_not_new_and_the_oldest_is_forgotten() {
        let mut recent = Recent::default();
        let dimensions = RECENT_INPUTS + 2;
        assert_eq!(
            recent.admit(&axis(0, dimensions), 7),
            Admitted {
                print: 7,
                new: true
            }
        );
        assert_eq!(
            recent.admit(&axis(0, dimensions), 8),
            Admitted {
                print: 7,
                new: false
            },
            "a repeat"
        );
        let mut copy = axis(0, dimensions);
        copy[1] = 0.1;
        let length = (1.0f32 + 0.01).sqrt();
        copy.iter_mut().for_each(|v| *v /= length);
        assert!(!recent.admit(&copy, 9).new, "a copy at cosine 0.995");
        for at in 1..=RECENT_INPUTS {
            assert!(recent.admit(&axis(at, dimensions), at as u64 + 10).new);
        }
        assert_eq!(recent.len(), RECENT_INPUTS);
        assert!(
            recent.admit(&axis(0, dimensions), 7).new,
            "forgotten, new again"
        );
    }

    fn unit(values: Vec<f32>) -> Vec<f32> {
        let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
        values.into_iter().map(|v| v / length).collect()
    }

    #[test]
    fn a_direction_near_one_input_alone_is_not_apart() {
        let mut far = Recent::default();
        (0..4).for_each(|at| assert!(far.admit(&axis(at, 8), at as u64).new));
        assert!(!far.apart(&axis(0, 8)), "at one input, the others far");
        assert!(far.apart(&unit(vec![1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0])));
        let mut near = Recent::default();
        for at in 1..5 {
            let mut member = axis(0, 8);
            member[at] = 0.25;
            assert!(near.admit(&unit(member), at as u64).new);
        }
        let centroid = axis(0, 8);
        let closest = 1.0 / (1.0f32 + 0.0625).sqrt();
        assert!(closest > CLOSE);
        assert!(near.apart(&centroid), "four inputs as close");
        assert!(far.apart(&[0.0; 8]), "a zero direction");
    }
}
