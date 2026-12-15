//! Births in a grown mapping: a unit is born only from inputs that agree.
//!
//! An input no unit covers (`rho_birth`) waits among the last
//! [`RECENT_INPUTS`] uncovered distinct inputs, in memory only: never
//! journalled, checkpointed, read or served, and gone after a restart, as
//! the recent inputs are (`super::super::recent`). Inputs are told apart by
//! the fingerprint that stands for them, so copies of one input wait once.
//! When at least [`PUBLISH_AFTER`] waiting inputs lie at centred cosine
//! `gather` or more to the newest (each placed by the current centre), one
//! unit is born at the mean of their placed directions with an equal share
//! for each, and they stop waiting: the unit rests on that many inputs from
//! its birth and is published with the rest of the state (`super::publish`).
//! At the bound a birth that retires no unit is refused, and the inputs
//! keep waiting.
use super::super::math::{dot, normalize};
use super::super::provisional::PUBLISH_AFTER;
use super::super::recent::{RECENT_INPUTS, SAME_INPUT};
use super::publish::Provisional;
use super::units::{slot_id, Birth};
use super::Core;
use std::collections::VecDeque;

/// The uncovered inputs waiting for a birth, oldest first: each input's
/// direction (unit length, the pool's space) and its fingerprint.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Waiting {
    inputs: VecDeque<(Vec<f32>, u64)>,
}

impl Waiting {
    /// `input` waits under `print` unless that print already does, or an
    /// input within `SAME_INPUT` of it does (it is that input, however long
    /// after it comes: the recent inputs may have forgotten it); the oldest
    /// is forgotten past [`RECENT_INPUTS`]. So no two waiting inputs are one
    /// input, and no group of them is.
    fn wait(&mut self, input: &[f32], print: u64) {
        let same = |(waiting, other): &(Vec<f32>, u64)| {
            *other == print || dot(waiting, input) >= SAME_INPUT
        };
        if self.inputs.iter().any(same) {
            return;
        }
        self.inputs.push_back((input.to_vec(), print));
        if self.inputs.len() > RECENT_INPUTS {
            self.inputs.pop_front();
        }
    }

    /// The prints given no longer wait.
    fn take(&mut self, prints: &[u64]) {
        self.inputs.retain(|(_, print)| !prints.contains(print));
    }

    /// How many inputs wait.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inputs.len()
    }
}

/// The waiting inputs alike to the newest: their prints, and their placed
/// directions summed.
struct Group {
    prints: Vec<u64>,
    sum: Vec<f32>,
}

impl Core {
    /// The waiting inputs whose placed direction lies at `gather` or more
    /// to `placed`'s.
    fn alike(&self, waiting: &Waiting, placed: &[f32]) -> Group {
        let mut group = Group {
            prints: Vec::new(),
            sum: vec![0.0; placed.len()],
        };
        for (input, print) in &waiting.inputs {
            let other = self.centre.place(input);
            if dot(&other, placed) >= self.config.gather {
                group.prints.push(*print);
                group.sum.iter_mut().zip(&other).for_each(|(s, v)| *s += v);
            }
        }
        group
    }

    /// `input` (placed as `placed`) is covered by no unit: it waits, and a
    /// unit is born from it and the waiting inputs alike to it once there
    /// are enough. Whether a unit was born.
    pub(super) fn gather(
        &mut self,
        input: &[f32],
        placed: &[f32],
        print: u64,
        provisional: &mut Provisional,
    ) -> bool {
        provisional.waiting.wait(input, print);
        let Group { prints, mut sum } = self.alike(&provisional.waiting, placed);
        if prints.len() < PUBLISH_AFTER || normalize(&mut sum) == 0.0 {
            return false;
        }
        let free = self.units.slots.iter().position(Option::is_none);
        let slot = free.unwrap_or(self.units.slots.len());
        let won = prints.len() as u64;
        let limits = (self.config.max_units, self.config.idle_events);
        match self.units.birth_of(&sum, won, self.events, limits) {
            Birth::Replaced(id) => {
                self.links.drop_unit(id);
                provisional.gathered(id, &prints);
            }
            Birth::Born => provisional.gathered(slot_id(slot), &prints),
            Birth::Refused => return false,
        }
        provisional.waiting.take(&prints);
        true
    }
}
