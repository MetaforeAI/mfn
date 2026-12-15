//! `grown`: a synaptic layer that grows units in embedding space.
//!
//! Units ("neurons") are points in the centred embedding space. Every
//! embedding a turn brings is placed (minus the space's running mean, unit
//! length) and joins the unit whose inputs it is most like (`gather`): its
//! likeness to a unit at cosine `c` whose centre averages `n` inputs is
//! the pairwise cosine `rho` of `n` inputs for which one more lies at `c`
//! to their mean. Below `rho_birth` no unit covers it and it waits, in
//! memory only, among the last uncovered inputs; a unit is born at the mean
//! of at least `PUBLISH_AFTER` distinct waiting inputs at cosine `gather` or
//! more to the newest (up to `max_units`), so every unit rests on that many
//! inputs from its birth. Co-firing units are pulled together (gravity) and merge
//! when their centres pass `merge_above`; the pull saturates with each
//! unit's `pull_budget`, so the displacement gravity causes a unit is
//! bounded and replaying the same events cannot merge everything that
//! co-fires (a newborn unit has its whole budget); at the bound, a birth retires the
//! unit idle longest if it has not fired for `idle_events` events, and is
//! refused otherwise. An embedding's code is its k winners by margin.
//!
//! What an event relates its input to is every used item, wherever it
//! lies, except the input itself again (an item within `SAME_INPUT` of the
//! input). An event with none teaches no connection; one with some teaches
//! both ways, the input's pairs to those items and each item's units to the
//! input.
//!
//! Learned connections ([`links`]): feed-forward keyed on (context unit,
//! input unit) pairs plus unconditional rows, code gravity
//! between units co-firing in one embedding's code, and (off by default)
//! event gravity: an affinity between units that fire in the same event for
//! different embeddings, "regions that fire together pull on each other".
//! Event gravity moves no centre: pulling a context's region toward the
//! regions it leads to would erase the distinctions the conjunction reads
//! (the unbounded code pull already costs accuracy). It is used as a softer
//! association than the exact pair: a (context unit, input unit) pair whose
//! feed-forward row holds less than unit mass borrows, for the shortfall,
//! the rows of the pairs its units are attracted to: (context unit, unit
//! attracted to the input unit) and (unit attracted to the context unit,
//! input unit), each scaled by the pull and by `borrow`. The borrowed rows
//! are still pair rows, so the context still selects what applies.
//!
//! The conjunction: `activate(x, context)` merges a canonical context activation
//! set into trace `h` (k strongest units; empty effective context is the
//! unconditional key), codes `x` as `a`, and sums the feed-forward rows of every
//! (context unit, input unit) pair weighted by `h_i * a_k`. Because the rows
//! are keyed on the pair, the context selects which input connections apply:
//! unsupported pairs fall back to unconditional learned relations. Each predicted
//! unit's value is then divided by the number of feed-forward rows it is
//! spread over (counted by weight): a unit many inputs lead to says little
//! about any one. The result is that prediction (unit length) plus
//! `input_share` of the input's own code, then spread one step along
//! gravity. With nothing learned for the conjunction
//! the activation is the input's code alone. The readout is the activation
//! rendered through the units' centres, `u = sum_u value_u * centre_u` (unit
//! length, a direction of the centred space), then put back into the pool's
//! space: `normalize(mean + spread * u)` (`Centre::render`), so its cosine
//! to a raw embedding is on the scale of two raw embeddings' cosine.
mod activate;
mod check;
mod codec;
mod gather;
mod grain;
mod learn;
mod links;
mod publish;
mod rows;
mod units;

use super::codes::{fired, Codes, Fired};
use super::math::Centre;
use super::{Activation, Directions, Event, Mapping, MappingError, RelationReadout, Size};
#[cfg(test)]
pub(crate) use activate::{CONTEXT_SUPPORT, RHO_NEAR};
pub use grain::Grain;
use links::Links;
use units::Units;

/// Every parameter of a grown mapping. Fixed for its life; saved with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrownConfig {
    pub dimensions: usize,
    /// Hard bound on live units.
    pub max_units: usize,
    /// An input no unit covers at this likeness or more waits for a birth.
    /// Set on embeddinggemma (768 dimensions); another embedder's cosine
    /// scale may want another value.
    pub rho_birth: f32,
    /// A birth gathers the waiting inputs at this centred cosine or more to
    /// the newest (embeddinggemma's scale, as `rho_birth`).
    pub gather: f32,
    /// Merge two co-firing units when their cosine passes this.
    pub merge_above: f32,
    /// Winners in one code and units in the context trace.
    pub code_width: usize,
    /// Most entries in one learned row.
    pub fan_out: usize,
    /// Hebbian rate, scaled per update by the pre-synaptic activity.
    pub learning_rate: f32,
    /// Gravity's pull on co-firing centres per event.
    pub gravity: f32,
    /// The most gravity may ever pull one unit, as a sum of its pull rates:
    /// the pull saturates, so the displacement gravity causes is bounded.
    pub pull_budget: f32,
    /// Retained experimental codec field; set-based context does not use recurrence.
    pub persistence: f32,
    /// The input's own code, relative to the unit-length prediction.
    pub input_share: f32,
    /// One gravity step's share in the activation.
    pub spread: f32,
    /// A unit unfired this many events may be retired at the bound.
    pub idle_events: u64,
    /// Event gravity's Hebbian rate: each unit of one embedding learns an
    /// affinity to the units of the same event's other embeddings (input,
    /// context items, used). Zero: no affinity is learned.
    pub event_gravity: f32,
    /// How much a (context unit, input unit) pair short of evidence borrows
    /// through the affinity: the rows of the pairs its units are attracted
    /// to, scaled by the pull and by the pair's shortfall. Zero: none.
    pub borrow: f32,
}

impl GrownConfig {
    /// The defaults, fixed before the bench was run on its test split
    /// (`pull_budget` was added later and chosen on the tune split only;
    /// `rho_birth` and `gather` were chosen offline on generated
    /// session-shaped text embedded by embeddinggemma, in a model of this
    /// mapping, and are that embedder's).
    #[must_use]
    pub fn for_dimensions(dimensions: usize) -> Self {
        Self {
            dimensions,
            max_units: 256,
            rho_birth: 0.5,
            gather: 0.3,
            merge_above: 0.75,
            code_width: 4,
            fan_out: 16,
            learning_rate: 0.3,
            gravity: 0.05,
            pull_budget: 1.0,
            persistence: 0.5,
            input_share: 0.25,
            spread: 0.25,
            idle_events: 2_000,
            event_gravity: 0.0,
            borrow: 0.0,
        }
    }
}

impl GrownConfig {
    /// Why no grown mapping can hold this configuration, if none can: the
    /// same checks a restore makes, so every constructed state restores.
    pub(crate) fn fault(&self) -> Option<&'static str> {
        let floats = [
            self.rho_birth,
            self.gather,
            self.merge_above,
            self.learning_rate,
            self.gravity,
            self.pull_budget,
            self.persistence,
            self.input_share,
            self.spread,
            self.event_gravity,
            self.borrow,
        ];
        if floats.iter().any(|value| !value.is_finite()) {
            return Some("non-finite parameter");
        }
        let sane = self.dimensions > 0
            && (1..=u32::MAX as usize - 1).contains(&self.max_units)
            && self.code_width > 0
            && self.fan_out > 0
            && self.pull_budget >= 0.0
            && self.event_gravity >= 0.0
            && self.borrow >= 0.0;
        (!sane).then_some("grown parameter out of range")
    }
}

/// One grown state: units, the connections between them and the space's
/// centre. A [`Grown`] mapping holds two (`publish`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Core {
    config: GrownConfig,
    seed: u64,
    events: u64,
    refused: u64,
    centre: Centre,
    units: Units,
    links: Links,
}

impl Core {
    fn new(config: GrownConfig, seed: u64) -> Self {
        Self {
            config,
            seed,
            events: 0,
            refused: 0,
            centre: Centre::new(config.dimensions),
            units: Units::default(),
            links: Links::default(),
        }
    }
}

/// A grown mapping. Holds units and connections, never a memory. Learning
/// moves its live state; its rows, saved state and every read are its
/// published state, which holds nothing provisional
/// (`super::provisional`).
#[derive(Debug, Clone, PartialEq)]
pub struct Grown {
    published: Core,
    /// `None` while nothing is provisional: the live state is the published.
    live: Option<Box<Core>>,
    provisional: publish::Provisional,
}

impl Grown {
    /// An empty mapping: no units until something is learned. The seed is
    /// kept for the format; this variant draws nothing at random.
    ///
    /// # Errors
    /// A non-finite or out-of-range parameter: a state built from it could
    /// not be restored.
    pub fn new(config: GrownConfig, seed: u64) -> Result<Self, MappingError> {
        if let Some(fault) = config.fault() {
            return Err(MappingError::InvalidConfig(fault));
        }
        Ok(Self::from_core(Core::new(config, seed)))
    }

    /// Project a relation away from this mapping's published centre.
    pub(super) fn orient_published(&self, direction: Vec<f32>) -> Vec<f32> {
        self.published.centre.orient(direction)
    }
    /// Events refused for a wrong length, a non-finite value or a
    /// zero-length embedding.
    #[must_use]
    pub fn refused_events(&self) -> u64 {
        self.published.refused
    }

    /// Stored (published) connection entries, over all three kinds.
    #[must_use]
    pub fn connections(&self) -> usize {
        self.published.links.entries()
    }
}

/// What the tests read of a grown mapping.
#[cfg(test)]
impl Grown {
    /// The published centre's mean.
    pub(crate) fn published_mean(&self) -> &[f32] {
        &self.published.centre.mean
    }

    /// How many uncovered inputs wait for a birth.
    pub(crate) fn waiting(&self) -> usize {
        self.provisional.waiting.len()
    }

    /// `input` placed by the live centre (unit length).
    pub(crate) fn placed(&self, input: &[f32]) -> Vec<f32> {
        self.live().centre.place(input)
    }

    /// The likeness of `input` to the live unit it is most like.
    pub(crate) fn likeness_to_live(&self, input: &[f32]) -> f32 {
        let live = self.live();
        let likeliest = live.units.likeliest(&live.centre.place(input));
        likeliest.map_or(0.0, |(_, rho)| rho)
    }

    /// The live units for tests of growth, publication and identity.
    pub(crate) fn unit_population(&self) -> &Units {
        &self.live().units
    }
}

impl Core {
    /// The learned prediction alone (no input share, no gravity spread),
    /// the input's own winning units left out, rendered through the units'
    /// centres and oriented away from the centre (`Centre::orient`), with
    /// the mode, support count and strength backing it.
    fn relation_evidence(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Result<RelationReadout, MappingError> {
        let read = Directions::read(self.config.dimensions, input, context)?;
        if self.events == 0 {
            return Ok(RelationReadout::unlearned());
        }
        let Some(found) = self.related_evidence(read.input(), &read.context()) else {
            return Ok(RelationReadout::abstained());
        };
        let direction = self.units.decode(&found.values, self.config.dimensions);
        let Some(related) = super::related_or_none(self.centre.orient(direction)) else {
            return Ok(RelationReadout::abstained());
        };
        Ok(RelationReadout::answered(
            related,
            found.mode,
            found.support,
            found.strength,
            found.input_cosine,
        ))
    }

    fn activation(&self, input: &[f32], context: &[&[f32]]) -> Activation {
        match Directions::read(self.config.dimensions, input, context) {
            Ok(read) => Activation::new(self.respond(read.input(), &read.context())),
            Err(error) => Activation::refused(error),
        }
    }

    /// The activation-weighted sum of the units' centres (the input's own
    /// share is already in the activation, as its code), a direction of the
    /// centred space, rendered into the pool's space by the centre.
    fn readout_of(&self, input: &[f32], context: &[&[f32]]) -> Result<Vec<f32>, MappingError> {
        let read = Directions::read(self.config.dimensions, input, context)?;
        let values = self.respond(read.input(), &read.context());
        let direction = self.units.decode(&values, self.config.dimensions);
        Ok(self.centre.render(direction))
    }
}

impl Mapping for Grown {
    fn activate(&self, input: &[f32], context: &[&[f32]]) -> Activation {
        self.published.activation(input, context)
    }

    fn readout(&self, input: &[f32], context: &[&[f32]]) -> Result<Vec<f32>, MappingError> {
        self.published.readout_of(input, context)
    }

    fn relation_evidence(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Result<RelationReadout, MappingError> {
        self.published.relation_evidence(input, context)
    }

    fn learn(&mut self, event: &Event) {
        let dimensions = self.published.config.dimensions;
        match Directions::event(dimensions, event) {
            Ok(directions) => directions.with_event(|event| self.absorb(event)),
            Err(_) => self.refuse(),
        }
    }

    fn warm_embeddings(&mut self, inputs: &[&[f32]]) -> usize {
        Grown::warm_embeddings(self, inputs)
    }

    /// The published state.
    fn save(&self) -> Vec<u8> {
        codec::save(&self.published)
    }

    fn restore(bytes: &[u8]) -> Result<Self, MappingError> {
        codec::restore(bytes).map(Self::from_core)
    }

    fn size(&self) -> Size {
        Size {
            bytes: self.save().len(),
            units: self.published.units.live(),
        }
    }
}

impl Codes for Grown {
    fn code(&self, input: &[f32]) -> Result<Vec<Fired>, MappingError> {
        let shown = &self.published;
        let read = Directions::read(shown.config.dimensions, input, &[])?;
        let code = shown.code_of(read.input());
        Ok(fired(code, |slot| shown.units.id_at(slot)))
    }

    /// The unit's centre (a direction of the centred space) rendered into
    /// the pool's space by the mapping's centre.
    fn direction(&self, unit: u32) -> Option<Vec<f32>> {
        let shown = &self.published;
        let slot = shown.units.slot_of(unit)?;
        let centre = shown.units.centre(slot).to_vec();
        super::related_or_none(shown.centre.render(centre))
    }
}
