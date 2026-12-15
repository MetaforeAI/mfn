//! How coarse a grown mapping's units are: a read for measurement (the
//! benches). It changes nothing and nothing in the layer calls it.
use super::Grown;
use crate::v2::mapping::Directions;

/// The units of a grown mapping and what they rest on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grain {
    /// Units in the live state.
    pub live: usize,
    /// Units in the published state.
    pub published: usize,
    /// Live units nothing moved since they were last published.
    pub settled: usize,
    /// For every other live unit: how many inputs count in what moved it
    /// since it was last published (or since its birth).
    pub counted: Vec<usize>,
}

impl Grown {
    /// The live and published units and what each live unit rests on.
    #[must_use]
    pub fn grain(&self) -> Grain {
        let live = self.live.as_deref().unwrap_or(&self.published);
        let mut grain = Grain {
            live: live.units.live(),
            published: self.published.units.live(),
            ..Grain::default()
        };
        let slots = live.units.slots.iter().enumerate();
        for (slot, _) in slots.filter(|(_, unit)| unit.is_some()) {
            match self.provisional.counted(slot) {
                Some(count) => grain.counted.push(count),
                None => grain.settled += 1,
            }
        }
        grain
    }

    /// Whether the unit `input` would win now (the likeliest live unit,
    /// when its likeness reaches `rho_birth`) is published. `None` for an input the
    /// boundary refuses; `Some(false)` when no live unit covers it.
    #[must_use]
    pub fn won_by_published(&self, input: &[f32]) -> Option<bool> {
        let live = self.live.as_deref().unwrap_or(&self.published);
        let read = Directions::read(live.config.dimensions, input, &[]).ok()?;
        let placed = live.centre.place(read.input());
        let likeliest = live.units.likeliest(&placed);
        let covered = likeliest.filter(|&(_, rho)| rho >= live.config.rho_birth);
        let published = |slot: u32| {
            let id = live.units.id_at(slot);
            id.is_some() && self.published.units.id_at(slot) == id
        };
        Some(covered.is_some_and(|(slot, _)| published(slot)))
    }
}
