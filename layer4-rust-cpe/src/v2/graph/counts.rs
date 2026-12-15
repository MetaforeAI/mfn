//! Entry counts of a pool's mapping and the bytes they are charged. The charge is a
//! function of the counts alone, so a mapping rebuilt from rows is charged exactly
//! what the incrementally maintained one was.
use super::{charge, transitions::Change, MemoryRow, Row, RowKey, SessionIndex, Stats};
use mfn_core::v2::MemoryId;

/// Pool transition entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::v2) struct Pairs {
    pub pairs: usize,
    pub sources: usize,
}

impl Pairs {
    pub fn created(&mut self, change: Change) {
        self.pairs += usize::from(change.pair);
        self.sources += usize::from(change.source);
    }

    pub fn emptied(&mut self, change: Change) {
        self.pairs -= usize::from(change.pair);
        self.sources -= usize::from(change.source);
    }

    fn bytes(self) -> usize {
        self.pairs * charge::entry::<(MemoryId, MemoryId), Stats>()
            + self.sources * charge::entry::<MemoryId, u64>()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::v2) struct Counts {
    pub rows: usize,
    /// Session-key bytes the rows hold, one copy each.
    pub row_bytes: usize,
    pub follows: usize,
    pub known: usize,
    pub sessions: usize,
    pub session_bytes: usize,
    pub pool: Pairs,
}

/// The maps a pool holds whatever its size, each charged one root node.
const ROOTS: usize = charge::root::<RowKey, Row>()
    + 2 * charge::root::<MemoryRow, ()>()
    + charge::root::<MemoryId, u64>()
    + charge::root::<(MemoryId, MemoryId), Stats>()
    + charge::root::<MemoryId, u64>()
    + charge::root::<String, SessionIndex>();

/// One session entry and the root of its row index.
const SESSION: usize = charge::entry::<String, SessionIndex>() + charge::root::<MemoryRow, ()>();

/// The most one row can add: its entries (the row, its place under its memory, in
/// its session and under the memory it follows), a new known ID for itself and for
/// the memory it follows, and a new transition and source in the pool.
const ROW_AT_MOST: usize = charge::entry::<RowKey, Row>()
    + 3 * charge::entry::<MemoryRow, ()>()
    + 2 * charge::entry::<MemoryId, u64>()
    + charge::entry::<(MemoryId, MemoryId), Stats>()
    + charge::entry::<MemoryId, u64>();

impl Counts {
    pub fn bytes(self) -> usize {
        ROOTS
            + self.rows * (charge::entry::<RowKey, Row>() + 2 * charge::entry::<MemoryRow, ()>())
            + self.row_bytes
            + self.follows * charge::entry::<MemoryRow, ()>()
            + self.known * charge::entry::<MemoryId, u64>()
            + self.sessions * SESSION
            + self.session_bytes
            + self.pool.bytes()
    }
}

/// An upper bound of what `rows` rows of one experience add: every entry counted as
/// new, and the session's entry when it has none yet.
pub(in crate::v2) fn growth_at_most(rows: usize, session_bytes: usize, new_session: bool) -> usize {
    let session = if new_session {
        SESSION + session_bytes
    } else {
        0
    };
    rows * (ROW_AT_MOST + session_bytes) + session
}
