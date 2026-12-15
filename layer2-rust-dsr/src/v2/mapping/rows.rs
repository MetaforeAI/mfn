//! A mapping's state as rows, so a durable owner can keep absolute rows and
//! write only the rows one event changed.
//!
//! The rows of a state are a header (key [`HEADER_KEY`], sorting first:
//! configuration, seed, counters, the space's centre and the number of rows
//! the state holds) and one row per independently changing part (a unit, a
//! learned row, a column, a cell). Keys are bytes, unique, and ascend in the
//! state's own order. A row never names a memory and never holds one.
//!
//! `rows` -> `from_rows` gives back a state that saves byte-identically, and
//! `delta(before)` applied to `before` gives back `self` exactly: replaying
//! rows recomputes nothing.
use super::{Mapping, MappingError};

/// One row: key and value bytes.
pub type Row = (Vec<u8>, Vec<u8>);

/// The key of the header row; it sorts before every other row.
pub const HEADER_KEY: &[u8] = &[0];

/// The part of a mapping's setup a header row of the same variant differs
/// in: the configuration (its parameters) or the seed (another pool's).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SetupPart {
    Parameters,
    Seed,
}

impl SetupPart {
    /// The first part that differs, configuration before seed.
    pub(crate) fn of(parameters_differ: bool, seed_differs: bool) -> Option<Self> {
        if parameters_differ {
            Some(Self::Parameters)
        } else if seed_differs {
            Some(Self::Seed)
        } else {
            None
        }
    }
}

/// What one event changed: the rows to write (header first, keys
/// ascending) and the keys to remove (ascending).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Delta {
    pub put: Vec<Row>,
    pub delete: Vec<Vec<u8>>,
}

impl Delta {
    /// Key and value bytes over every row written plus every key removed.
    #[must_use]
    pub fn bytes(&self) -> usize {
        let written: usize = self.put.iter().map(|(k, v)| k.len() + v.len()).sum();
        written + self.delete.iter().map(Vec::len).sum::<usize>()
    }
}

/// A mapping that can be written and rebuilt as rows.
pub trait RowState: RowShape + Clone {
    /// The whole state, header first, keys strictly ascending.
    fn rows(&self) -> Vec<Row>;
    /// The rows of `self` that differ bit for bit from `before`'s (the
    /// header always), and the keys `before` holds that `self` does not.
    /// `before` must share the configuration and seed.
    fn delta(&self, before: &Self) -> Delta;
    /// A state with `self`'s configuration and seed holding only what a
    /// header row says; its other rows follow. Nothing is allocated for a
    /// header of another setup.
    ///
    /// # Errors
    /// Bytes that are not a header row of this variant, or
    /// [`MappingError::SetupMismatch`] for a header of another setup.
    fn blank_from(&self, header: &[u8]) -> Result<Self, MappingError>;
    /// Installs one row. A header must carry this state's configuration and
    /// seed; nothing is checked across rows until [`RowShape::validate`].
    ///
    /// # Errors
    /// A malformed row, an unknown key, or [`MappingError::SetupMismatch`]
    /// for a header of another setup.
    fn put_row(&mut self, key: &[u8], value: &[u8]) -> Result<(), MappingError>;
    /// Removes the row at `key`.
    ///
    /// # Errors
    /// A key this variant never deletes or that holds nothing.
    fn delete_row(&mut self, key: &[u8]) -> Result<(), MappingError>;
    /// Whether `delta`, as `self.delta(before)` wrote it (every row of `self`
    /// for a first state, `before` `None`), would install and leave a state
    /// that restores: the rows it writes parse as replay and recovery parse
    /// them, its header declares `self`'s shape, and every cross-row rule its
    /// changes touch holds. Rows it does not write are `before`'s and were
    /// checked when they were written, so only the changed rows are read
    /// (and, where a row is removed, what could still name it); nothing is
    /// saved or hashed whole.
    ///
    /// # Errors
    /// The first rule broken.
    fn check_delta(&self, before: Option<&Self>, delta: &Delta) -> Result<(), MappingError>;
}

/// What a state's rows amount to, read from its shape without encoding.
pub trait RowShape: Mapping {
    /// Rows the state holds now, the header included.
    fn row_count(&self) -> usize;
    /// The row count a header row declares.
    ///
    /// # Errors
    /// Bytes that are not a header row of this variant.
    fn declared_rows(header: &[u8]) -> Result<usize, MappingError>;
    /// Every invariant a saved state must keep, checked across rows.
    ///
    /// # Errors
    /// The first invariant broken.
    fn validate(&self) -> Result<(), MappingError> {
        Self::restore(&self.save()).map(|_| ())
    }
    /// Whether `other` has the same configuration and seed.
    fn same_setup(&self, other: &Self) -> bool;
    /// Events learned from (refused events not counted).
    fn learned_events(&self) -> u64;
    /// Live units.
    fn units(&self) -> usize;
    /// Key and value bytes of every row, from the state's shape: nothing is
    /// encoded or hashed.
    fn row_bytes(&self) -> usize;
}

/// A state with `template`'s setup rebuilt from rows: the header first,
/// then every other row.
///
/// # Errors
/// No header first, a header of another setup, a malformed row, a count
/// other than the header declares, or a broken invariant.
pub fn from_rows<M: RowState>(template: &M, rows: &[Row]) -> Result<M, MappingError> {
    let Some(((key, header), rest)) = rows.split_first() else {
        return Err(MappingError::Truncated);
    };
    if key.as_slice() != HEADER_KEY {
        return Err(MappingError::Corrupt("rows must start with the header"));
    }
    let mut state = template.blank_from(header)?;
    for (key, value) in rest {
        state.put_row(key, value)?;
    }
    if state.row_count() != rows.len() || M::declared_rows(header)? != rows.len() {
        return Err(MappingError::Corrupt("row count differs from the header"));
    }
    state.validate()?;
    Ok(state)
}

/// Applies a delta whose first row is the header: its rows, then its
/// deletes; the result must hold the row count its header declares.
/// Cross-row invariants are left to [`RowShape::validate`].
///
/// # Errors
/// No header first, a header of another setup, a malformed row, an absent
/// delete or a count other than the header declares. The state may be
/// partly changed: callers apply to a state they discard on failure.
pub fn apply<M: RowState>(state: &mut M, delta: &Delta) -> Result<(), MappingError> {
    let Some((key, header)) = delta.put.first() else {
        return Err(MappingError::Truncated);
    };
    if key.as_slice() != HEADER_KEY {
        return Err(MappingError::Corrupt("a delta must start with the header"));
    }
    for (key, value) in &delta.put {
        state.put_row(key, value)?;
    }
    for key in &delta.delete {
        state.delete_row(key)?;
    }
    if state.row_count() != M::declared_rows(header)? {
        return Err(MappingError::Corrupt("row count differs from the header"));
    }
    Ok(())
}

/// Whether two float slices hold the same bits.
pub(crate) fn same_bits(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

/// Whether two sparse rows hold the same units and weight bits.
pub(crate) fn same_code(a: &[(u32, f32)], b: &[(u32, f32)]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.0 == y.0 && x.1.to_bits() == y.1.to_bits())
}

/// A key of `kind` followed by big-endian `parts`, so keys ascend as the
/// parts do.
pub(crate) fn key(kind: u8, parts: &[u32]) -> Vec<u8> {
    let mut key = Vec::with_capacity(1 + 4 * parts.len());
    key.push(kind);
    parts
        .iter()
        .for_each(|part| key.extend_from_slice(&part.to_be_bytes()));
    key
}

/// The kind and the big-endian parts of a key with exactly `count` parts.
pub(crate) fn parse_key(key: &[u8], count: usize) -> Result<(u8, Vec<u32>), MappingError> {
    let Some((&kind, rest)) = key.split_first() else {
        return Err(MappingError::Corrupt("empty row key"));
    };
    if rest.len() != 4 * count {
        return Err(MappingError::Corrupt("row key length"));
    }
    let parts = rest
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&chunk| u32::from_be_bytes(chunk))
        .collect();
    Ok((kind, parts))
}

/// Bytes of a sparse row as the codec writes it (length, then pairs).
pub(crate) fn code_bytes(length: usize) -> usize {
    8 + 8 * length
}

/// Bytes of a float array as the codec writes it (length, then values).
pub(crate) fn floats_bytes(length: usize) -> usize {
    8 + 4 * length
}
