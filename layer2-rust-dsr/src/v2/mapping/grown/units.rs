//! The grown units: points in the centred embedding space, born where the
//! space is not yet covered, moved by what they win, pulled together by
//! co-firing, merged when they meet and retired when idle at the bound.
use super::super::math::{decode, dot, normalize, winners, Code};
use super::super::provisional::{approach, Move};

/// One unit: its id, a unit-length centre, how often it won, the event it
/// last fired, and how much of its gravity budget it has used.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Unit {
    /// Names this unit for as long as it lives; never given to another
    /// (a merge keeps the survivor's, a retired unit's goes with it).
    pub(crate) id: u32,
    pub(crate) centre: Vec<f32>,
    pub(crate) won: u64,
    pub(crate) last: u64,
    pub(crate) pulled: f32,
}

/// Slots of units; a retired or merged unit leaves an empty slot that the
/// next birth reuses. Slot numbers are the activation's indices and are
/// reused; a unit's `id` is not: `next` is the id the next birth takes.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Units {
    pub(crate) slots: Vec<Option<Unit>>,
    pub(crate) next: u32,
}

/// What a birth did to the population.
pub(crate) enum Birth {
    /// A new unit in a free or new slot.
    Born,
    /// The idlest unit was retired and its slot reused: drop its links.
    Replaced(u32),
    /// At the bound with no unit idle long enough: no birth.
    Refused,
}

pub(super) fn slot_id(index: usize) -> u32 {
    u32::try_from(index).expect("unit slots are bounded far below u32::MAX")
}

impl Units {
    pub(crate) fn live(&self) -> usize {
        self.slots.iter().flatten().count()
    }

    pub(crate) fn is_live(&self, id: u32) -> bool {
        matches!(self.slots.get(id as usize), Some(Some(_)))
    }

    /// The slot of the live unit named `id`.
    pub(crate) fn slot_of(&self, id: u32) -> Option<u32> {
        let found = self
            .slots
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|unit| unit.id == id));
        found.map(slot_id)
    }

    /// The id of the live unit in `slot`.
    pub(crate) fn id_at(&self, slot: u32) -> Option<u32> {
        let found = self.slots.get(slot as usize).and_then(Option::as_ref);
        found.map(|unit| unit.id)
    }

    pub(crate) fn centre(&self, id: u32) -> &[f32] {
        &self.slots[id as usize]
            .as_ref()
            .expect("a live unit")
            .centre
    }

    /// Cosine of `placed` (unit length) to every live unit.
    pub(crate) fn scores(&self, placed: &[f32]) -> Vec<(u32, f32)> {
        let live = self.slots.iter().enumerate();
        let scored = live.filter_map(|(index, slot)| {
            slot.as_ref()
                .map(|unit| (slot_id(index), dot(placed, &unit.centre)))
        });
        scored.collect()
    }
}

impl Units {
    /// The `width` winners for `placed`.
    #[cfg(test)]
    pub(crate) fn code(&self, placed: &[f32], width: usize) -> Code {
        winners(self.scores(placed), width)
    }

    /// Only covered units may teach or answer for an input. A positive cosine
    /// alone does not make an unrelated unit a concept of that input.
    pub(crate) fn covered_code(&self, placed: &[f32], width: usize, floor: f32) -> Code {
        let covered = self.scores(placed).into_iter().filter(|&(slot, cosine)| {
            let unit = self.slots[slot as usize].as_ref().expect("live score");
            likeness(cosine, unit.won) >= floor
        });
        winners(covered.collect(), width)
    }

    /// Units whose direct centred cosine to `placed` reaches `min_cosine`,
    /// independent of win count (read-side near fallback).
    pub(crate) fn near_code(&self, placed: &[f32], width: usize, min_cosine: f32) -> Code {
        let near = self
            .scores(placed)
            .into_iter()
            .filter(|&(_, cosine)| cosine >= min_cosine);
        winners(near.collect(), width)
    }

    /// The live unit whose inputs `placed` is most like, and that likeness
    /// ([`likeness`]); ties to the lower slot.
    pub(crate) fn likeliest(&self, placed: &[f32]) -> Option<(u32, f32)> {
        let live = self.slots.iter().enumerate();
        let scored = live.filter_map(|(index, slot)| {
            let unit = slot.as_ref()?;
            Some((
                slot_id(index),
                likeness(dot(placed, &unit.centre), unit.won),
            ))
        });
        scored.fold(None, |best, (slot, rho)| match best {
            Some((_, top)) if top >= rho => best,
            _ => Some((slot, rho)),
        })
    }
}

impl Units {
    /// `values` (one per slot) rendered through the live units' centres.
    pub(crate) fn decode(&self, values: &[f32], dimensions: usize) -> Vec<f32> {
        let live = values.iter().zip(&self.slots);
        let weighted = live
            .filter_map(|(&value, slot)| slot.as_ref().map(|unit| (value, unit.centre.as_slice())));
        decode(weighted, dimensions)
    }

    /// Marks the code's units as having fired at `event`.
    pub(crate) fn fired(&mut self, code: &Code, event: u64) {
        for &(id, _) in code {
            if let Some(Some(unit)) = self.slots.get_mut(id as usize) {
                unit.last = event;
            }
        }
    }
}

/// How alike `placed` is to the inputs of a unit whose centre averages
/// `inputs` of them and lies at `cosine` to it: the pairwise cosine `rho`
/// of `n` unit inputs for which one more lies at `cosine` to their mean,
/// `cosine = rho sqrt(n) / sqrt(1 + (n - 1) rho)`, solved for `rho`. One
/// input: the cosine itself. A cosine at or below zero: zero.
pub(crate) fn likeness(cosine: f32, inputs: u64) -> f32 {
    let c2 = cosine.max(0.0) * cosine.max(0.0);
    let n = inputs.max(1) as f32;
    let rest = c2 * (n - 1.0);
    (rest + (rest * rest + 4.0 * n * c2).sqrt()) / (2.0 * n)
}

impl Units {
    /// A unit at `placed`, averaging `won` inputs, with the next id: a free or new slot
    /// below `bound`, or the slot of the unit idle longest when it has been
    /// idle `idle` events. Refused at the bound with no unit idle enough,
    /// and once every id has been given.
    pub(crate) fn birth_of(
        &mut self,
        placed: &[f32],
        won: u64,
        event: u64,
        (bound, idle): (usize, u64),
    ) -> Birth {
        if self.next == u32::MAX {
            return Birth::Refused;
        }
        let unit = Some(Unit {
            id: self.next,
            centre: placed.to_vec(),
            won,
            last: event,
            pulled: 0.0,
        });
        if let Some(free) = self.slots.iter().position(Option::is_none) {
            self.slots[free] = unit;
            self.next += 1;
            return Birth::Born;
        }
        if self.slots.len() < bound {
            self.slots.push(unit);
            self.next += 1;
            return Birth::Born;
        }
        let idlest =
            self.slots.iter().enumerate().filter_map(|(index, slot)| {
                slot.as_ref().map(|found| (found.last, found.won, index))
            });
        match idlest.min() {
            Some((last, _, index)) if event.saturating_sub(last) >= idle => {
                self.slots[index] = unit;
                self.next += 1;
                Birth::Replaced(slot_id(index))
            }
            _ => Birth::Refused,
        }
    }
}

impl Units {
    /// Unit `id` won at `event`: counted and marked.
    fn won(&mut self, id: u32, event: u64) -> &mut Unit {
        let unit = self.slots[id as usize].as_mut().expect("a live unit");
        unit.won += 1;
        unit.last = event;
        unit
    }

    /// Moves the winner toward `placed` by its running-mean rate (at least `floor`).
    /// Returns no move if `placed` is already at the centre.
    pub(crate) fn win_moving(
        &mut self,
        id: u32,
        placed: &[f32],
        event: u64,
        floor: f32,
    ) -> Option<Move> {
        let unit = self.won(id, event);
        let rate = rate_of(unit, floor);
        approach(&mut unit.centre, placed, rate)
    }
}

/// A unit's running-mean rate, at least `floor`.
fn rate_of(unit: &Unit, floor: f32) -> f32 {
    (1.0 / unit.won as f32).max(floor)
}

impl Units {
    /// Gravity: `a` and `b` each move toward the other by `rate` times the
    /// unspent share of their own `budget`, and spend what they moved; so
    /// the sum of one unit's pull rates never exceeds `budget`. Returns the
    /// move each made (`None`: it did not move).
    pub(crate) fn pull(
        &mut self,
        a: u32,
        b: u32,
        rate: f32,
        budget: f32,
    ) -> (Option<Move>, Option<Move>) {
        let (centre_a, centre_b) = (self.centre(a).to_vec(), self.centre(b).to_vec());
        let toward = |unit: &mut Unit, other: &[f32]| {
            let unspent = if budget > 0.0 {
                (1.0 - unit.pulled / budget).max(0.0)
            } else {
                0.0
            };
            let moved = approach(&mut unit.centre, other, rate * unspent)?;
            unit.pulled = (unit.pulled + moved.toward).min(budget);
            Some(moved)
        };
        let moved_a = toward(self.slots[a as usize].as_mut().expect("live"), &centre_b);
        let moved_b = toward(self.slots[b as usize].as_mut().expect("live"), &centre_a);
        (moved_a, moved_b)
    }
}

impl Units {
    /// `keep` absorbs `gone`: the centre is the win-weighted mean. Returns
    /// the move `keep`'s centre made toward `gone`'s.
    pub(crate) fn merge(&mut self, keep: u32, gone: u32) -> Move {
        let absorbed = self.slots[gone as usize].take().expect("a live unit");
        let unit = self.slots[keep as usize].as_mut().expect("a live unit");
        let (own, other) = (unit.won as f32, absorbed.won as f32);
        for (centre, &value) in unit.centre.iter_mut().zip(&absorbed.centre) {
            *centre = *centre * own + value * other;
        }
        let length = normalize(&mut unit.centre);
        unit.won += absorbed.won;
        unit.last = unit.last.max(absorbed.last);
        unit.pulled = unit.pulled.max(absorbed.pulled);
        Move {
            keep: own,
            toward: other,
            length,
        }
    }

    /// Of two units, the one that has won more (ties: the lower id) survives.
    pub(crate) fn survivor(&self, a: u32, b: u32) -> (u32, u32) {
        let won = |id: u32| self.slots[id as usize].as_ref().map_or(0, |unit| unit.won);
        if (won(b), a) > (won(a), b) {
            (b, a)
        } else {
            (a, b)
        }
    }
}
