//! The grown mapping's two states (see `super::super::provisional`).
//!
//! Learning moves the live state; each move of a live vector is recorded
//! as shares of the inputs it moved with since it was last published.
//! After every event the published state follows the live one as far as it
//! may: the counters always; the running centre once `PUBLISH_AFTER` inputs
//! count in what moved it; a unit (its centre and figures) once its centre
//! has, or when nothing unpublished moved it (only gravity toward published
//! centres, or nothing at all); a unit born since is published for the
//! first time once `PUBLISH_AFTER` inputs count, and until then does not
//! exist there. A unit gone from the live state is gone from the published
//! one. The published connections are the live ones among published units.
//! Rows, the saved state and every read are the published state's; the
//! live state and its shares are never written.
use super::super::math::Centre;
use super::super::provisional::{Move, Observed, Shares};
use super::super::recent::Recent;
use super::gather::Waiting;
use super::units::Unit;
use super::{Core, Grown};
use crate::v2::mapping::Event;

/// What each live vector moved with since it was last published: the
/// centre's observations, and each unit slot's shares. Memory only.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Provisional {
    pub(super) centre: Observed,
    units: Vec<Shares>,
    /// The recent inputs: which are new, and what may be published.
    pub(super) recent: Recent,
    /// The uncovered inputs waiting for a birth (`super::gather`).
    pub(super) waiting: Waiting,
}

impl Provisional {
    fn slot(&mut self, slot: u32) -> &mut Shares {
        let index = slot as usize;
        if self.units.len() <= index {
            self.units.resize(index + 1, Shares::default());
        }
        &mut self.units[index]
    }

    /// The unit in `slot` won `print` and moved by `step` (`None`: it was
    /// there already and did not move).
    pub(super) fn won(&mut self, slot: u32, print: u64, step: Option<Move>) {
        if let Some(step) = step {
            self.slot(slot).moved_to_input(step, print);
        }
    }

    /// Whether `print` moved the unit in `slot` since it was last
    /// published.
    pub(super) fn holds(&self, slot: u32, print: u64) -> bool {
        (self.units.get(slot as usize)).is_some_and(|shares| shares.holds(print))
    }

    /// A unit was born in `slot` at the mean of the inputs `prints`, each
    /// with an equal share.
    pub(super) fn gathered(&mut self, slot: u32, prints: &[u64]) {
        let mut shares = Shares::default();
        prints.iter().for_each(|&print| shares.credit(print, 1.0));
        *self.slot(slot) = shares;
    }
}

impl Provisional {
    /// The units in `a` and `b` moved by `moves` toward each other's live
    /// centres as they were before the pull: each gains the other's shares
    /// in proportion to its move.
    pub(super) fn pulled(&mut self, a: u32, b: u32, moves: (Option<Move>, Option<Move>)) {
        let (from_a, from_b) = (self.slot(a).clone(), self.slot(b).clone());
        if let Some(step) = moves.0 {
            self.slot(a).moved_to(step, &from_b);
        }
        if let Some(step) = moves.1 {
            self.slot(b).moved_to(step, &from_a);
        }
    }

    /// How many inputs count in what moved the unit in `slot` since it
    /// was last published; `None` when nothing did.
    pub(super) fn counted(&self, slot: usize) -> Option<usize> {
        let shares = self.units.get(slot).filter(|shares| !shares.is_empty());
        shares.map(Shares::counted)
    }

    /// The unit in `keep` absorbed the one in `gone` by `step`.
    pub(super) fn merged(&mut self, keep: u32, gone: u32, step: Move) {
        let absorbed = std::mem::take(self.slot(gone));
        self.slot(keep).moved_to(step, &absorbed);
    }
}

/// The published unit in one slot after the live unit there moved, and
/// what that unit still holds provisionally. A unit whose centre changed
/// is published only if `passes` (its served direction is apart from the
/// recent inputs); until then the published one stays as it was.
fn publish_unit(
    live: Option<&Unit>,
    shown: &mut Option<Unit>,
    pending: &mut Shares,
    passes: impl Fn(&Unit) -> bool,
) {
    let Some(unit) = live else {
        *shown = None;
        pending.clear();
        return;
    };
    let may = |was: &Unit| pending.publishable() && (was.centre == unit.centre || passes(unit));
    match shown {
        Some(was) if was.id == unit.id && !may(was) => {
            was.won = unit.won;
            was.last = unit.last;
            was.pulled = unit.pulled;
        }
        Some(was) if was.id == unit.id => {
            *was = unit.clone();
            pending.clear();
        }
        _ if pending.ready() && passes(unit) => {
            *shown = Some(unit.clone());
            pending.clear();
        }
        _ => *shown = None,
    }
}

/// The live centre, if it may be published: enough inputs count, and its
/// mean and every published direction it would render are apart from the
/// recent inputs.
fn centre_to_publish<'a>(
    live: &'a Centre,
    pending: &Observed,
    recent: &Recent,
    shown: &Core,
) -> Option<&'a Centre> {
    let units = shown.units.slots.iter().flatten();
    let directions = units.map(|unit| unit.centre.as_slice());
    let apart = || recent.centre_apart(live, directions);
    (pending.ready() && apart()).then_some(live)
}

impl Grown {
    pub(super) fn from_core(published: Core) -> Self {
        Self {
            published,
            live: None,
            provisional: Provisional::default(),
        }
    }

    /// Drops the live state and what it moved with: the published state is
    /// all there is, as after a restart.
    pub(super) fn forget_provisional(&mut self) {
        self.live = None;
        self.provisional = Provisional::default();
    }
}

impl Grown {
    /// One checked event on the live state, then publishing.
    pub(super) fn absorb(&mut self, event: &Event) {
        let published = &self.published;
        let live = self.live.get_or_insert_with(|| Box::new(published.clone()));
        live.absorb(event, &mut self.provisional);
        self.publish();
    }

    /// An event refused at the boundary: counted in both states.
    pub(super) fn refuse(&mut self) {
        self.published.refused += 1;
        if let Some(live) = self.live.as_mut() {
            live.refused += 1;
        }
    }

    /// Replays externally held embeddings into the in-RAM live/provisional
    /// buffers without incrementing `events`, without calling `links.relate` /
    /// `affine` / `attract`, and without modifying the published/saved state.
    pub fn warm_embeddings(&mut self, inputs: &[&[f32]]) -> usize {
        let dimensions = self.published.config.dimensions;
        let mut normalized = Vec::with_capacity(inputs.len());
        for &input in inputs {
            if let Ok(read) = super::Directions::read(dimensions, input, &[]) {
                normalized.push(read.input().to_vec());
            }
        }
        if normalized.is_empty() {
            return 0;
        }
        let published = &self.published;
        let live = self.live.get_or_insert_with(|| Box::new(published.clone()));
        let refs: Vec<&[f32]> = normalized.iter().map(Vec::as_slice).collect();
        live.warm_place(&refs, &mut self.provisional);
        refs.len()
    }
}

impl Grown {
    fn publish(&mut self) {
        let Some(live) = self.live.as_deref() else {
            return;
        };
        let shown = &mut self.published;
        let pending = &mut self.provisional;
        (shown.events, shown.refused) = (live.events, live.refused);
        if let Some(centre) =
            centre_to_publish(&live.centre, &pending.centre, &pending.recent, shown)
        {
            shown.centre = centre.clone();
            pending.centre.clear();
        }
        let slots = live.units.slots.len();
        shown.units.next = live.units.next;
        shown.units.slots.resize(slots, None);
        pending.units.resize(slots, Shares::default());
        let (centre, recent) = (&shown.centre, &pending.recent);
        let passes = |unit: &Unit| recent.apart(&centre.render(unit.centre.clone()));
        let each = live.units.slots.iter().zip(&mut shown.units.slots);
        for ((unit, shown), pending) in each.zip(&mut pending.units) {
            publish_unit(unit.as_ref(), shown, pending, passes);
        }
        shown.links = live.links.restricted(|unit| shown.units.is_live(unit));
    }

    /// The live state (the published one when nothing is provisional).
    #[cfg(test)]
    pub(super) fn live(&self) -> &Core {
        self.live.as_deref().unwrap_or(&self.published)
    }
}
