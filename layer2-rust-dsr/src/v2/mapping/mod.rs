//! Layer 2 as a learned mapping over the embedding space: a pure library with
//! no I/O, no clock, no threads and no hash-map iteration.
//!
//! Layer 1 owns every memory and its embedding. A [`Mapping`] stores no
//! memory, no embedding of a memory and no memory id: it holds only units
//! placed in the embedding space and the connections between them that use
//! has strengthened ("what fires together wires together"). It answers one
//! question, [`Mapping::activate`]: given an input embedding and the
//! embeddings of what was recently active, which learned activation follows.
//! Two activations are compared with [`Activation::similarity`]; a caller
//! that wants to rank its own candidates activates each candidate with an
//! empty context and compares, on the fly, nothing kept here.
//!
//! At scale a caller cannot activate every stored memory, so
//! [`Mapping::readout`] renders an activation back into the embedding space:
//! one unit-length pattern that layer 1 searches with plain cosine against
//! the raw embeddings it holds. The mapping compares in the centred space
//! (the running mean subtracted), but the readout is in the pool's own
//! space: the centred direction `u` is put back as
//! `normalize(mean + spread * u)` with `spread = sqrt(max(0, 1 - |mean|^2))`
//! (the typical distance of a unit-length embedding from the mean), so
//! cos(v, readout) is on the scale of cos(v, input) and a readout that
//! carries only the input's own code stays near the input. That holds for
//! unit-length embeddings, so the mapping works on directions: every
//! embedding entering [`Mapping::learn`], [`Mapping::activate`] or
//! [`Mapping::readout`] (input, context, used) is taken at unit length at
//! this boundary ([`Directions`]), whatever its scale; a zero-length one is
//! refused. The readout uses only the mapping's own units and running mean,
//! never a stored memory.
//!
//! [`Mapping::relation`] answers a second question: what has use related
//! to the input, other than the input itself. It reads the learned
//! prediction alone (no input share), leaves the input's own winning units
//! out, and renders the rest as a direction orthogonal to the centre, not
//! at the centre as the readout is. Measured on the relation bench's
//! development pairings (their embeddings, the bench's teaching events
//! replayed), the mean of a conversation's learned embeddings sits nearest
//! the conversation's own concept, so a pattern that carries the mean
//! ranks that concept's memories first whatever the relation says.
//!
//! Every variant is deterministic: the same seed, configuration and event
//! sequence give byte-identical saved state on every run. The arithmetic is
//! IEEE-754 single precision with `+ - * /` and `sqrt` only (all correctly
//! rounded), summed in a fixed order, so the state is also expected to be
//! bit-identical across machines that do not fuse multiply-adds; that has
//! not been tested on a second architecture.
pub mod associative;
mod codec;
pub mod codes;
mod directions;
pub mod grown;
mod math;
pub mod provisional;
pub mod recent;
pub mod rows;
pub mod sparse;
mod stream;

pub use codes::{Codes, Fired, CODE_WIDTH};
pub(crate) use directions::Directions;
pub use rows::{Delta, Row, RowShape, RowState};
pub use stream::Stream;

/// Why a call or a saved state was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MappingError {
    /// An input, context or used embedding of the wrong length.
    #[error("expected {expected} dimensions, found {found}")]
    DimensionMismatch { expected: usize, found: usize },
    /// NaN or infinity in an embedding.
    #[error("non-finite value in an embedding")]
    NonFinite,
    /// An all-zero embedding: it has no direction.
    #[error("zero-length embedding")]
    ZeroLength,
    /// A saved state that ends early.
    #[error("saved state is truncated")]
    Truncated,
    /// Bytes that are not a saved state of this variant.
    #[error("saved state has the wrong magic")]
    BadMagic,
    /// A saved state written by another format version.
    #[error("saved state version {0} is not supported")]
    UnsupportedVersion(u16),
    /// A saved state whose contents break an invariant.
    #[error("saved state is corrupt: {0}")]
    Corrupt(&'static str),
    /// A configuration no state could be built from, or saved and restored
    /// with: a non-finite parameter, or one out of range.
    #[error("configuration refused: {0}")]
    InvalidConfig(&'static str),
    /// A header row of another configuration or seed than the state it is
    /// installed into.
    #[error("rows of another configuration or seed")]
    SetupMismatch,
}

/// What fired together in one turn: the input, the context that was active
/// (most recent last), and the patterns that were delivered and used, all as
/// embeddings. There are no ids: the mapping learns the space, not the items.
#[derive(Debug, Clone, Copy)]
pub struct Event<'a> {
    pub input: &'a [f32],
    pub context: &'a [&'a [f32]],
    pub used: &'a [&'a [f32]],
}

/// A learned activation: one value per unit of the mapping that produced it.
/// Activations from the same mapping state are comparable.
#[derive(Debug, Clone, PartialEq)]
pub struct Activation {
    values: Vec<f32>,
    refused: Option<MappingError>,
}

impl Activation {
    pub(crate) fn new(values: Vec<f32>) -> Self {
        Self {
            values,
            refused: None,
        }
    }

    /// The activation of a refused call: no values, and the reason.
    pub(crate) fn refused(error: MappingError) -> Self {
        Self {
            values: Vec::new(),
            refused: Some(error),
        }
    }

    #[must_use]
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// Why the call was refused, when it was.
    #[must_use]
    pub fn refusal(&self) -> Option<&MappingError> {
        self.refused.as_ref()
    }

    /// Cosine of the two activations; 0 when either is all zero or refused.
    #[must_use]
    pub fn similarity(&self, other: &Self) -> f32 {
        if self.values.len() != other.values.len() {
            return 0.0;
        }
        math::cosine(&self.values, &other.values)
    }
}

/// A relation readout, `None` when nothing related is learned, or the
/// refusal of a bad call.
pub type RelationResult = Result<Option<Vec<f32>>, MappingError>;

/// How a relation readout was produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationMode {
    Unlearned,
    Abstained,
    Covered,
    Near,
    Contextual,
}

impl RelationMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unlearned => "unlearned",
            Self::Abstained => "abstained",
            Self::Covered => "covered",
            Self::Near => "near",
            Self::Contextual => "contextual",
        }
    }
}

/// A relation readout together with the mode, support count, focused strength
/// and best raw cosine between the input and the matched units' rendered centres.
#[derive(Debug, Clone, PartialEq)]
pub struct RelationReadout {
    pub related: Option<Vec<f32>>,
    pub mode: RelationMode,
    pub support: u32,
    pub strength: f64,
    pub input_cosine: f64,
}

impl RelationReadout {
    #[must_use]
    pub const fn unlearned() -> Self {
        Self {
            related: None,
            mode: RelationMode::Unlearned,
            support: 0,
            strength: 0.0,
            input_cosine: 0.0,
        }
    }

    #[must_use]
    pub const fn abstained() -> Self {
        Self {
            related: None,
            mode: RelationMode::Abstained,
            support: 0,
            strength: 0.0,
            input_cosine: 0.0,
        }
    }

    #[must_use]
    pub fn answered(
        related: Vec<f32>,
        mode: RelationMode,
        support: u32,
        strength: f64,
        input_cosine: f64,
    ) -> Self {
        let clean = if strength.is_finite() && strength > 0.0 {
            strength
        } else {
            0.0
        };
        let cosine = if input_cosine.is_finite() {
            input_cosine.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        Self {
            related: Some(related),
            mode,
            support,
            strength: clean,
            input_cosine: cosine,
        }
    }
}

/// The state's size: its saved bytes and its live units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub bytes: usize,
    pub units: usize,
}

/// Layer 2's whole surface. No memory id appears anywhere.
///
/// `relation` renders what use has related to `input` under `context` (without
/// the input's own winning units) as one unit-length pattern orthogonal to the
/// mapping's centre (`Centre::orient`), so a stored embedding's cosine to it
/// measures offset along the relation with no gain for lying near the mean;
/// `None` when nothing related is learned.
pub trait Mapping: Sized {
    /// Learned activation for `input` given `context` (most recent last; may be empty).
    fn activate(&self, input: &[f32], context: &[&[f32]]) -> Activation;
    /// Activation rendered as one unit-length pattern in the pool's embedding space.
    ///
    /// # Errors
    /// A wrong-length, non-finite or zero-length embedding.
    fn readout(&self, input: &[f32], context: &[&[f32]]) -> Result<Vec<f32>, MappingError>;
    /// Relation readout together with mode, support count, strength and input cosine.
    ///
    /// # Errors
    /// A wrong-length, non-finite or zero-length embedding.
    fn relation_evidence(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Result<RelationReadout, MappingError>;
    /// Learned relation pattern orthogonal to the centre; `None` when nothing related.
    ///
    /// # Errors
    /// A wrong-length, non-finite or zero-length embedding.
    fn relation(&self, input: &[f32], context: &[&[f32]]) -> RelationResult {
        Ok(self.relation_evidence(input, context)?.related)
    }
    /// Strengthens what fired together in `event`, each embedding taken as its direction.
    fn learn(&mut self, event: &Event);
    /// Replays externally held embeddings into in-RAM provisional buffers without
    /// counting events or changing committed relations or saved state.
    fn warm_embeddings(&mut self, _inputs: &[&[f32]]) -> usize {
        0
    }
    /// The whole state, exactly.
    fn save(&self) -> Vec<u8>;
    /// The state `save` wrote; refuses anything else.
    ///
    /// # Errors
    /// A truncated, foreign, corrupt or other-version state.
    fn restore(bytes: &[u8]) -> Result<Self, MappingError>;
    fn size(&self) -> Size;
}

/// A relation pattern, or `None` when it is all zero: nothing related.
pub(crate) fn related_or_none(pattern: Vec<f32>) -> Option<Vec<f32>> {
    pattern.iter().any(|&value| value != 0.0).then_some(pattern)
}

/// `values` (one per unit) with the units of `own` zeroed and nothing
/// negative kept; `None` when no unit is left with a positive value.
pub(crate) fn without_own(mut values: Vec<f32>, own: &math::Code) -> Option<Vec<f32>> {
    for &(unit, _) in own {
        if let Some(value) = values.get_mut(unit as usize) {
            *value = 0.0;
        }
    }
    values.iter_mut().for_each(|value| *value = value.max(0.0));
    related_or_none(values)
}

/// Every embedding of an event, in a fixed order: context, input, used.
pub(crate) fn event_embeddings<'a>(event: &'a Event<'a>) -> impl Iterator<Item = &'a [f32]> + 'a {
    let context = event.context.iter().copied();
    context
        .chain(std::iter::once(event.input))
        .chain(event.used.iter().copied())
}

#[cfg(test)]
mod tests;
