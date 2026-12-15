//! What the layers above read from a mapping: the units an input fires (its
//! code) and where a unit points (its direction).
//!
//! A code is the mapping's name for a place in the space: the strongest
//! units the input's direction fires, each by a local unit id. A unit id
//! names one unit for as long as it lives and is never given to another:
//! `grown` numbers its units at birth from a counter it keeps (a merge keeps
//! the survivor's id, a retired or merged-away unit's id goes with it);
//! `sparse` has a fixed set of columns that never die, numbered by column.
//! A direction is a unit's place rendered into the pool's own space (the
//! space the embeddings came from, not the mapping's centred one), at unit
//! length. Both reads are pure.
use super::math::{strongest, Code};
use super::MappingError;

/// The most units in one code.
pub const CODE_WIDTH: usize = 4;

/// One unit an input fires: its local id and its strength in (0, 1].
pub type Fired = (u32, f32);

/// The two reads the layers above make of a mapping.
pub trait Codes {
    /// The units `input` (taken as its direction) fires, strongest first
    /// (ties to the lower id), at most [`CODE_WIDTH`], strengths in (0, 1].
    /// Empty when the mapping has no unit it fires.
    ///
    /// # Errors
    /// A wrong-length, non-finite or zero-length input.
    fn code(&self, input: &[f32]) -> Result<Vec<Fired>, MappingError>;

    /// The direction of the live unit `unit` in the pool's space, unit
    /// length; `None` for an id no live unit has, or a unit with no
    /// direction (a `grown` unit born exactly at the centre).
    fn direction(&self, unit: u32) -> Option<Vec<f32>>;
}

/// A slot-numbered code as a code of ids: the [`CODE_WIDTH`] strongest
/// entries, each slot renamed by `id_of` (an entry with no id is dropped),
/// strongest first, strengths at most 1.
pub(crate) fn fired(code: Code, id_of: impl Fn(u32) -> Option<u32>) -> Vec<Fired> {
    let mut named: Vec<Fired> = strongest(code, CODE_WIDTH)
        .into_iter()
        .filter_map(|(slot, weight)| id_of(slot).map(|id| (id, weight.min(1.0))))
        .collect();
    named.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    named
}
