//! Experimental associative heads for the native owner. Grown remains the
//! sole owner of published unit IDs, directions and generic activation.
mod codec;
mod head;
mod rows;

use super::grown::{Grown, GrownConfig};
use super::provisional::PUBLISH_AFTER;
use super::{
    Activation, Codes, Directions, Event, Fired, Mapping, MappingError, RelationMode,
    RelationReadout, RowShape, Size,
};
use head::Head;
use mfn_core::v2::MAX_VECTOR_DIMENSION;

/// The matched bottleneck's hidden transfer function.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Linear,
    Mlp,
}

/// Only published multi-contributor unit directions supply the head; its
/// signed sketches reduce dimensions, not a guarantee of irreversibility.
#[derive(Clone, Debug)]
pub struct Associative {
    mode: Mode,
    dimensions: usize,
    seed: u64,
    base: Grown,
    head: Head,
    head_present: bool,
}

impl Associative {
    /// # Errors
    /// Dimensions outside the native vector-space limit.
    pub fn new(mode: Mode, dimensions: usize, seed: u64) -> Result<Self, MappingError> {
        if !(1..=MAX_VECTOR_DIMENSION).contains(&dimensions) {
            return Err(MappingError::InvalidConfig("associative dimensions"));
        }
        let base = Grown::new(GrownConfig::for_dimensions(dimensions), seed)?;
        Ok(Self {
            mode,
            dimensions,
            seed,
            base,
            head: Head::new(dimensions, seed),
            head_present: true,
        })
    }

    /// # Errors
    /// Unknown, unsupported or malformed header.
    pub fn header_mode(header: &[u8]) -> Result<Mode, MappingError> {
        let frame = codec::header(header)?;
        Grown::declared_rows(frame.inner)?;
        Ok(frame.mode)
    }

    /// Categorical routing: not even a raw cue's overlap score reaches the head.
    fn pattern(&self, x: &[f32]) -> Option<(u32, Vec<f32>)> {
        let id = self.base.code(x).ok()?.first()?.0;
        Some((id, self.base.direction(id)?))
    }

    fn patterns(&self, items: &[&[f32]]) -> Vec<Vec<f32>> {
        items
            .iter()
            .filter_map(|x| self.pattern(x).map(|(_, d)| d))
            .collect()
    }
}

impl Associative {
    fn teach(&mut self, event: &Event) {
        let Some((id, cue)) = self.pattern(event.input) else {
            return;
        };
        let targets: Vec<_> = event
            .used
            .iter()
            .filter(|x| super::math::dot(x, event.input) < super::recent::SAME_INPUT)
            .filter_map(|x| self.pattern(x))
            .filter(|(target, _)| *target != id)
            .map(|(_, d)| d)
            .collect();
        if targets.is_empty() {
            return;
        }
        let context = self.patterns(event.context);
        let context: Vec<_> = context.iter().map(Vec::as_slice).collect();
        let used: Vec<_> = targets.iter().map(Vec::as_slice).collect();
        self.head.learn(
            &Event {
                input: &cue,
                context: &context,
                used: &used,
            },
            self.seed,
            self.mode,
        );
    }

    fn check_head(&self) -> Result<(), MappingError> {
        if !self.head_present || self.head.updates > self.base.learned_events() {
            return Err(MappingError::Corrupt(
                "associative head missing or ahead of events",
            ));
        }
        if self.head.updates == 0 && self.head != Head::new(self.dimensions, self.seed) {
            return Err(MappingError::Corrupt("untrained head has changed"));
        }
        Ok(())
    }
}

impl Associative {
    fn read_relation_evidence(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Result<RelationReadout, MappingError> {
        let read = Directions::read(self.dimensions, input, context)?;
        if self.base.learned_events() == 0 {
            return Ok(RelationReadout::unlearned());
        }
        let Some((_, cue)) = self.pattern(read.input()) else {
            return Ok(RelationReadout::abstained());
        };
        let context = self.patterns(&read.context());
        let context: Vec<_> = context.iter().map(Vec::as_slice).collect();
        let Some((direction, strength)) = self.head.predict(&cue, &context, self.seed, self.mode)
        else {
            return Ok(RelationReadout::abstained());
        };
        let Some(related) = super::related_or_none(self.base.orient_published(direction)) else {
            return Ok(RelationReadout::abstained());
        };
        let support = u32::try_from(self.head.updates).unwrap_or(u32::MAX);
        let mode = if !context.is_empty() && support >= PUBLISH_AFTER as u32 {
            RelationMode::Contextual
        } else {
            RelationMode::Covered
        };
        let input_cosine = f64::from(super::math::dot(read.input(), &cue)).clamp(-1.0, 1.0);
        Ok(RelationReadout::answered(
            related,
            mode,
            support,
            strength,
            input_cosine,
        ))
    }
}

impl Associative {
    fn restore_bytes(bytes: &[u8]) -> Result<Self, MappingError> {
        let frame = codec::split(bytes)?;
        let mut value = Self::new(frame.mode, frame.dimensions, frame.seed)?;
        let base = Grown::restore(frame.inner)?;
        if !value.base.same_setup(&base) {
            return Err(MappingError::SetupMismatch);
        }
        value.base = base;
        value.head.install(frame.rest)?;
        value.check_head()?;
        Ok(value)
    }
}

impl Mapping for Associative {
    fn activate(&self, input: &[f32], context: &[&[f32]]) -> Activation {
        self.base.activate(input, context)
    }
    fn readout(&self, input: &[f32], context: &[&[f32]]) -> Result<Vec<f32>, MappingError> {
        self.base.readout(input, context)
    }
    fn relation_evidence(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Result<RelationReadout, MappingError> {
        self.read_relation_evidence(input, context)
    }
    fn learn(&mut self, event: &Event) {
        self.base.learn(event);
        if let Ok(read) = Directions::event(self.dimensions, event) {
            read.with_event(|e| self.teach(e));
        }
    }
    fn warm_embeddings(&mut self, inputs: &[&[f32]]) -> usize {
        self.base.warm_embeddings(inputs)
    }
    fn save(&self) -> Vec<u8> {
        let mut bytes = codec::frame(self, &self.base.save());
        bytes.extend(self.head.encode());
        bytes
    }
    fn restore(bytes: &[u8]) -> Result<Self, MappingError> {
        Self::restore_bytes(bytes)
    }
    fn size(&self) -> Size {
        let base = self.base.size();
        Size {
            units: base.units,
            bytes: codec::PREFIX + base.bytes + self.head.data_len(),
        }
    }
}

impl Codes for Associative {
    fn code(&self, input: &[f32]) -> Result<Vec<Fired>, MappingError> {
        self.base.code(input)
    }
    fn direction(&self, unit: u32) -> Option<Vec<f32>> {
        self.base.direction(unit)
    }
}
