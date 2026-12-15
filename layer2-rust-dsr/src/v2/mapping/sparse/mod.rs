//! `sparse`: a fixed population in the spatial-pooler shape.
//!
//! `units` columns each hold a feed-forward weight vector over the centred
//! embedding space (seeded random directions at birth, moved by Hebbian
//! competitive learning toward what they win). An embedding's code is the
//! `active` columns with the highest overlap, weighted by their margin
//! (k-winners-take-all). Lateral weights between columns carry a decaying
//! context trace across the context sequence: before each item the trace
//! plus one lateral step is scaled by `persistence`, the item's code is
//! added, and the `active` strongest columns remain.
//!
//! The conjunction: every column has `cells`; each cell has lateral
//! (context) weights over the columns plus a "no context" input, and output
//! weights over the columns. Under a context trace `h`, an active column's
//! cell whose context weights best match `h` is selected; only that cell's
//! output weights ("leads to") contribute to the prediction. So the context
//! gates which of an input column's connections apply, multiplicatively
//! (cell score * column weight), rather than adding a vector. In learning,
//! a column whose best cell matches `h` below `match_floor` takes a fresh
//! cell while it has one, and the selected cell's context and output weights
//! move toward `h` and the used patterns' code. The activation is the
//! prediction (unit length) plus `input_share` of the input's own code. The
//! readout renders it through the columns' feed-forward weights,
//! `u = sum_u value_u * feed_u` (a direction of the centred space), then
//! back into the pool's space: `normalize(mean + spread * u)`.
//! Size never changes with use: it is fixed by the configuration.
mod cells;
mod codec;
mod columns;
mod live;
mod rows;

use super::codes::{fired, Codes, Fired};
use super::math::Centre;
use super::stream::Stream;
use super::{Activation, Directions, Event, Mapping, MappingError, RelationReadout, Size};

const FEED_DOMAIN: u64 = u64::from_le_bytes(*b"l2s-feed");

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SparseConfig {
    pub dimensions: usize,
    pub units: usize,
    /// Winners per code and columns in the context trace.
    pub active: usize,
    pub cells: usize,
    /// Hebbian rate for cells and lateral weights, scaled by activity.
    pub learning_rate: f32,
    /// Hebbian rate for a winning column's feed-forward weights.
    pub feed_rate: f32,
    pub persistence: f32,
    pub input_share: f32,
    /// A best cell scoring below this takes a fresh cell while one is left.
    pub match_floor: f32,
}

impl SparseConfig {
    /// The defaults, fixed before the bench was run on its test split.
    #[must_use]
    pub fn for_dimensions(dimensions: usize) -> Self {
        Self {
            dimensions,
            units: 256,
            active: 12,
            cells: 8,
            learning_rate: 0.3,
            feed_rate: 0.05,
            persistence: 0.5,
            input_share: 0.25,
            match_floor: 0.3,
        }
    }
}

impl SparseConfig {
    /// Why no sparse mapping can hold this configuration, if none can: the
    /// same checks a restore makes, so every constructed state restores.
    pub(crate) fn fault(&self) -> Option<&'static str> {
        let floats = [
            self.learning_rate,
            self.feed_rate,
            self.persistence,
            self.input_share,
            self.match_floor,
        ];
        if floats.iter().any(|value| !value.is_finite()) {
            return Some("non-finite parameter");
        }
        let counts = [self.dimensions, self.units, self.active, self.cells];
        let bounded = self.units < u32::MAX as usize && self.cells <= 1 << 16;
        let sane = counts.iter().all(|&count| count > 0) && bounded;
        (!sane).then_some("sparse parameter out of range")
    }
}

/// A sparse mapping. Every weight is per column or per cell, never per memory.
#[derive(Debug, Clone, PartialEq)]
pub struct Sparse {
    config: SparseConfig,
    seed: u64,
    events: u64,
    refused: u64,
    centre: Centre,
    /// `units x dimensions`, rows unit length.
    feed: Vec<f32>,
    /// `units x units`: column -> column across consecutive context items.
    lateral: Vec<f32>,
    /// `(units * cells) x (units + 1)`; the last input is "no context".
    cell_context: Vec<f32>,
    /// `(units * cells) x units`.
    cell_output: Vec<f32>,
    /// Events each cell has learned from.
    cell_use: Vec<u32>,
    /// What learning moves of the centre and the columns before it is
    /// published (`live`); `None` while nothing is provisional.
    live: Option<Box<live::Live>>,
}

impl Sparse {
    /// Seeded random feed-forward directions; every learned weight zero.
    ///
    /// # Errors
    /// A zero count, a count out of range or a non-finite parameter: a
    /// state built from it could not be restored.
    pub fn new(config: SparseConfig, seed: u64) -> Result<Self, MappingError> {
        if let Some(fault) = config.fault() {
            return Err(MappingError::InvalidConfig(fault));
        }
        let mut stream = Stream::new(seed, FEED_DOMAIN);
        let mut feed: Vec<f32> = (0..config.units * config.dimensions)
            .map(|_| stream.symmetric())
            .collect();
        feed.chunks_mut(config.dimensions).for_each(|row| {
            super::math::normalize(row);
        });
        let cells = config.units * config.cells;
        Ok(Self {
            config,
            seed,
            events: 0,
            refused: 0,
            centre: Centre::new(config.dimensions),
            feed,
            lateral: vec![0.0; config.units * config.units],
            cell_context: vec![0.0; cells * (config.units + 1)],
            cell_output: vec![0.0; cells * config.units],
            cell_use: vec![0; cells],
            live: None,
        })
    }

    #[must_use]
    pub fn refused_events(&self) -> u64 {
        self.refused
    }

    /// The live columns, for tests.
    #[cfg(test)]
    pub(crate) fn live_feed(&self) -> &[f32] {
        self.live.as_deref().map_or(&self.feed, |live| &live.feed)
    }

    /// The published centre's mean, for tests.
    #[cfg(test)]
    pub(crate) fn published_mean(&self) -> &[f32] {
        &self.centre.mean
    }
}

impl Sparse {
    /// The cells' prediction alone (no input share), the input's own
    /// winning columns left out, rendered through the columns' feed-forward
    /// weights and oriented away from the centre (`Centre::orient`), with
    /// the mode, support count and strength backing it.
    fn relation_readout(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Result<RelationReadout, MappingError> {
        let dimensions = self.config.dimensions;
        let read = Directions::read(dimensions, input, context)?;
        if self.events == 0 {
            return Ok(RelationReadout::unlearned());
        }
        let Some(found) = self.related_evidence(read.input(), &read.context()) else {
            return Ok(RelationReadout::abstained());
        };
        let rows = found
            .values
            .iter()
            .copied()
            .zip(self.feed.chunks(dimensions));
        let direction = super::math::decode(rows, dimensions);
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
}

impl Mapping for Sparse {
    fn activate(&self, input: &[f32], context: &[&[f32]]) -> Activation {
        match Directions::read(self.config.dimensions, input, context) {
            Ok(read) => Activation::new(self.respond(read.input(), &read.context())),
            Err(error) => Activation::refused(error),
        }
    }

    /// The activation-weighted sum of the columns' feed-forward weight
    /// vectors (the input's own share is already in the activation, as its
    /// code), a direction of the centred space, rendered into the pool's
    /// space by the centre.
    fn readout(&self, input: &[f32], context: &[&[f32]]) -> Result<Vec<f32>, MappingError> {
        let dimensions = self.config.dimensions;
        let read = Directions::read(dimensions, input, context)?;
        let values = self.respond(read.input(), &read.context());
        let rows = values.iter().copied().zip(self.feed.chunks(dimensions));
        Ok(self.centre.render(super::math::decode(rows, dimensions)))
    }

    fn relation_evidence(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Result<RelationReadout, MappingError> {
        self.relation_readout(input, context)
    }

    fn learn(&mut self, event: &Event) {
        match Directions::event(self.config.dimensions, event) {
            Ok(directions) => directions.with_event(|event| self.absorb(event)),
            Err(_) => self.refused += 1,
        }
    }

    fn save(&self) -> Vec<u8> {
        codec::save(self)
    }

    fn restore(bytes: &[u8]) -> Result<Self, MappingError> {
        codec::restore(bytes)
    }

    fn size(&self) -> Size {
        Size {
            bytes: self.save().len(),
            units: self.config.units,
        }
    }
}

impl Codes for Sparse {
    /// A column's id is its index: columns are fixed and never die.
    fn code(&self, input: &[f32]) -> Result<Vec<Fired>, MappingError> {
        let read = Directions::read(self.config.dimensions, input, &[])?;
        Ok(fired(self.code_of(read.input()), Some))
    }

    /// The column's feed-forward weights (a direction of the centred space)
    /// rendered into the pool's space by the mapping's centre.
    fn direction(&self, unit: u32) -> Option<Vec<f32>> {
        let dimensions = self.config.dimensions;
        let row = self.feed.chunks(dimensions).nth(unit as usize)?;
        super::related_or_none(self.centre.render(row.to_vec()))
    }
}
