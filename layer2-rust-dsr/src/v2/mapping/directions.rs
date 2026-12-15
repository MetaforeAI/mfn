//! The mapping's boundary: every embedding a call brings is checked and taken
//! as its direction, so no caller can hand the arithmetic a scale it was not
//! built for. Layer 1's stored embeddings are never touched: this works on the
//! call's own copy.
use super::{Event, MappingError};
use std::borrow::Cow;

/// A squared length within this of 1 is unit length at single precision
/// (2^-16, so a length within about 7.6e-6 of 1): such an embedding enters
/// as it is, bit for bit. Every embedding this boundary scales comes out
/// within about 2^-23 of unit squared length, so taking a direction twice
/// gives the same bits as taking it once, and an embedder's unit-length
/// output is never perturbed.
const UNIT_SLACK: f64 = 1.0 / 65_536.0;

/// One embedding as a direction: the right length, every value finite and
/// not all zero; scaled to unit length in double precision (where neither
/// the sum of squares of finite single-precision values nor its root can
/// overflow or underflow) unless it already is unit length.
fn direction(dimensions: usize, embedding: &[f32]) -> Result<Cow<'_, [f32]>, MappingError> {
    if embedding.len() != dimensions {
        return Err(MappingError::DimensionMismatch {
            expected: dimensions,
            found: embedding.len(),
        });
    }
    if embedding.iter().any(|value| !value.is_finite()) {
        return Err(MappingError::NonFinite);
    }
    let squared: f64 = embedding
        .iter()
        .map(|&value| f64::from(value) * f64::from(value))
        .sum();
    if squared == 0.0 {
        return Err(MappingError::ZeroLength);
    }
    if (squared - 1.0).abs() <= UNIT_SLACK {
        return Ok(Cow::Borrowed(embedding));
    }
    // The largest value over the length is at least 1/sqrt(dimensions): the
    // scaled embedding is finite, unit length and never all zero.
    let length = squared.sqrt();
    let unit = embedding
        .iter()
        .map(|&value| (f64::from(value) / length) as f32);
    Ok(Cow::Owned(unit.collect()))
}

/// Directions of a whole list, checked in order.
fn all<'a>(
    dimensions: usize,
    embeddings: &[&'a [f32]],
) -> Result<Vec<Cow<'a, [f32]>>, MappingError> {
    embeddings
        .iter()
        .map(|embedding| direction(dimensions, embedding))
        .collect()
}

/// The directions of one call's embeddings.
pub(crate) struct Directions<'a> {
    input: Cow<'a, [f32]>,
    context: Vec<Cow<'a, [f32]>>,
    used: Vec<Cow<'a, [f32]>>,
}

impl<'a> Directions<'a> {
    /// A read's input and context, checked context first, as an event is.
    pub(crate) fn read(
        dimensions: usize,
        input: &'a [f32],
        context: &[&'a [f32]],
    ) -> Result<Self, MappingError> {
        let context = all(dimensions, context)?;
        Ok(Self {
            input: direction(dimensions, input)?,
            context,
            used: Vec::new(),
        })
    }

    /// An event's embeddings, checked in its fixed order: context, input,
    /// used.
    pub(crate) fn event(dimensions: usize, event: &Event<'a>) -> Result<Self, MappingError> {
        let context = all(dimensions, event.context)?;
        let input = direction(dimensions, event.input)?;
        Ok(Self {
            input,
            context,
            used: all(dimensions, event.used)?,
        })
    }

    pub(crate) fn input(&self) -> &[f32] {
        &self.input
    }

    pub(crate) fn context(&self) -> Vec<&[f32]> {
        self.context.iter().map(AsRef::as_ref).collect()
    }

    /// `apply` on the event these directions make.
    pub(crate) fn with_event<R>(&self, apply: impl FnOnce(&Event) -> R) -> R {
        let context = self.context();
        let used: Vec<&[f32]> = self.used.iter().map(AsRef::as_ref).collect();
        apply(&Event {
            input: &self.input,
            context: &context,
            used: &used,
        })
    }
}
