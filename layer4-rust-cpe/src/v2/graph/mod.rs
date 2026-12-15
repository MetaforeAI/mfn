//! Layer 4's mapping of one pool over layer 1's memories: which memory follows
//! which, and when. The rows are the canonical state: one per memory that arrived
//! in an experience, holding the memory ID, the session, the experience's time and
//! the memory it follows (with the interval). Everything else here is derived from
//! the rows in `insert`/`remove`/`unfollow` and is identical whatever order the rows
//! are applied or restored in. No content, label or embedding is held.
mod charge;
mod counts;
mod transitions;

pub(in crate::v2) use counts::{growth_at_most, Counts};
pub(in crate::v2) use transitions::{Stats, Transitions};

use super::experience::Follow;
use mfn_core::v2::{MemoryId, ReceiptIdentity};
use std::collections::{BTreeMap, BTreeSet};

/// A row's place: its experience's journal sequence and its position in `arrived`.
pub(in crate::v2) type RowKey = (u64, u8);
/// A row listed under a memory: (memory, sequence, position).
pub(in crate::v2) type MemoryRow = (MemoryId, u64, u8);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::v2) struct Row {
    pub memory_id: MemoryId,
    /// The session key `<kind>:<id>`.
    pub session: String,
    pub occurred_at_us: u64,
    pub follows: Option<Follow>,
    pub receipt: ReceiptIdentity,
}

#[derive(Default)]
pub(in crate::v2) struct SessionIndex {
    /// The session's rows of each memory, in arrival order.
    rows: BTreeSet<MemoryRow>,
    /// The session's latest row: kept by `insert` and `remove`, so restore and replay,
    /// which apply rows through them, keep it too.
    latest: Option<RowKey>,
}

#[derive(Default)]
pub(in crate::v2) struct Graph {
    rows: BTreeMap<RowKey, Row>,
    /// The rows of each memory, in arrival order.
    by_memory: BTreeSet<MemoryRow>,
    /// The rows that follow each memory, in arrival order.
    by_source: BTreeSet<MemoryRow>,
    /// Every memory ID a row names, with how many times.
    known: BTreeMap<MemoryId, u64>,
    pool: Transitions,
    sessions: BTreeMap<String, SessionIndex>,
    counts: Counts,
}

fn span(memory: MemoryId) -> std::ops::RangeInclusive<MemoryRow> {
    (memory, 0, 0)..=(memory, u64::MAX, u8::MAX)
}

impl Graph {
    pub fn counts(&self) -> Counts {
        self.counts
    }

    pub fn rows(&self) -> usize {
        self.rows.len()
    }

    pub fn row(&self, key: RowKey) -> Option<&Row> {
        self.rows.get(&key)
    }

    pub fn pool(&self) -> &Transitions {
        &self.pool
    }
}

impl Graph {
    /// Whether a row names `memory`, as its own or as the memory it follows.
    pub fn knows(&self, memory: MemoryId) -> bool {
        self.known.contains_key(&memory)
    }

    /// Memory IDs kept: the pool's capacity bounds them.
    pub fn known(&self) -> usize {
        self.counts.known
    }

    pub fn has_session(&self, key: &str) -> bool {
        self.sessions.contains_key(key)
    }

    /// The rows of `memory`, in arrival order.
    pub fn rows_of(&self, memory: MemoryId) -> impl DoubleEndedIterator<Item = RowKey> + '_ {
        self.by_memory.range(span(memory)).map(|row| (row.1, row.2))
    }

    /// The rows that follow `memory`, in arrival order.
    pub fn followers_of(&self, memory: MemoryId) -> impl Iterator<Item = RowKey> + '_ {
        self.by_source.range(span(memory)).map(|row| (row.1, row.2))
    }
}

impl Graph {
    /// The latest row of `memory` in `session` recorded before `before`.
    pub fn row_before(&self, session: &str, memory: MemoryId, before: RowKey) -> Option<RowKey> {
        let rows = &self.sessions.get(session)?.rows;
        let row = rows
            .range((memory, 0, 0)..(memory, before.0, before.1))
            .next_back()?;
        Some((row.1, row.2))
    }

    /// The latest row of `session`: the highest journal sequence, then position.
    pub fn latest_in(&self, session: &str) -> Option<RowKey> {
        self.sessions.get(session)?.latest
    }

    /// Latest occurrence time in this session, never another session's reuse.
    pub fn time_in(&self, session: &str, memory: MemoryId) -> Option<u64> {
        let key = self.row_before(session, memory, (u64::MAX, u8::MAX))?;
        self.row(key).map(|row| row.occurred_at_us)
    }

    /// Recorded rows newest first, following earlier arrivals within the same session.
    /// A predecessor with no row of its own is named by the last row's `follows`.
    pub fn lineage(&self, mut next: Option<RowKey>) -> impl Iterator<Item = &Row> {
        std::iter::from_fn(move || {
            let key = next.take()?;
            let row = self.row(key)?;
            next = row
                .follows
                .and_then(|f| self.row_before(&row.session, f.memory_id, key));
            Some(row)
        })
    }
}

impl Graph {
    pub fn insert(&mut self, key: RowKey, row: Row) {
        let memory = row.memory_id;
        let fresh = self.by_memory.insert((memory, key.0, key.1));
        debug_assert!(fresh, "a row is inserted once");
        self.counts.rows += 1;
        self.counts.row_bytes += row.session.len();
        self.reference(memory);
        let session = row.session.clone();
        if !self.sessions.contains_key(&session) {
            self.counts.sessions += 1;
            self.counts.session_bytes += session.len();
        }
        let index = self.sessions.entry(session).or_default();
        index.rows.insert((memory, key.0, key.1));
        index.latest = index.latest.max(Some(key));
        if let Some(follow) = row.follows {
            self.link(key, &row, follow);
        }
        self.rows.insert(key, row);
    }
}

impl Graph {
    /// Removes a row with the transition into it; the caller unfollows the rows
    /// that follow its memory when that memory is going.
    pub fn remove(&mut self, key: RowKey) -> Option<Row> {
        let mut row = self.rows.remove(&key)?;
        if let Some(follow) = row.follows.take() {
            self.unlink(key, &row, follow);
        }
        self.by_memory.remove(&(row.memory_id, key.0, key.1));
        self.counts.rows -= 1;
        self.counts.row_bytes -= row.session.len();
        self.release(row.memory_id);
        let index = self.sessions.get_mut(&row.session).expect("row session");
        index.rows.remove(&(row.memory_id, key.0, key.1));
        if index.latest == Some(key) {
            // Only when the latest row goes: one pass over the session's rows.
            index.latest = index.rows.iter().map(|row| (row.1, row.2)).max();
        }
        if index.rows.is_empty() {
            self.sessions.remove(&row.session);
            self.counts.sessions -= 1;
            self.counts.session_bytes -= row.session.len();
        }
        Some(row)
    }
}

impl Graph {
    /// Drops the transition into a row, keeping the row: its source is going.
    pub fn unfollow(&mut self, key: RowKey) {
        let Some(mut row) = self.rows.remove(&key) else {
            return;
        };
        if let Some(follow) = row.follows.take() {
            self.unlink(key, &row, follow);
        }
        self.rows.insert(key, row);
    }
}

impl Graph {
    fn link(&mut self, key: RowKey, row: &Row, follow: Follow) {
        let source = follow.memory_id;
        self.by_source.insert((source, key.0, key.1));
        self.counts.follows += 1;
        self.reference(source);
        let pool = self.pool.add(source, row.memory_id, follow.interval_us);
        self.counts.pool.created(pool);
    }

    fn unlink(&mut self, key: RowKey, row: &Row, follow: Follow) {
        let source = follow.memory_id;
        self.by_source.remove(&(source, key.0, key.1));
        self.counts.follows -= 1;
        self.release(source);
        let pool = self.pool.remove(source, row.memory_id, follow.interval_us);
        self.counts.pool.emptied(pool);
    }

    fn reference(&mut self, memory: MemoryId) {
        let references = self.known.entry(memory).or_default();
        self.counts.known += usize::from(*references == 0);
        *references += 1;
    }

    fn release(&mut self, memory: MemoryId) {
        let Some(references) = self.known.get_mut(&memory) else {
            return;
        };
        *references -= 1;
        if *references == 0 {
            self.known.remove(&memory);
            self.counts.known -= 1;
        }
    }
}

#[cfg(test)]
impl Graph {
    /// The counts recomputed from the maps themselves; `counts` must equal them.
    pub fn recount(&self) -> Counts {
        let mut counts = Counts {
            rows: self.rows.len(),
            row_bytes: self.rows.values().map(|row| row.session.len()).sum(),
            follows: self.by_source.len(),
            known: self.known.len(),
            sessions: self.sessions.len(),
            session_bytes: self.sessions.keys().map(String::len).sum(),
            ..Counts::default()
        };
        counts.pool.pairs = self.pool.pairs();
        counts.pool.sources = self.pool.sources();
        counts
    }

    /// Entries of the sessions' row indexes: one per row.
    pub fn session_rows(&self) -> usize {
        self.sessions.values().map(|index| index.rows.len()).sum()
    }
}
