//! The sparse mapping's live columns (see `super::super::provisional`).
//!
//! The vectors a sparse mapping derives from embeddings are the running
//! centre and the columns' feed-forward weights. Learning moves live copies
//! of them, recording the shares of the inputs each moved with; the
//! published ones (the mapping's own `centre` and `feed`, what rows, the
//! saved state and every read use) follow a live column, or the live
//! centre, once `PUBLISH_AFTER` inputs count in what moved it since it was
//! last published. A column's seeded start is not an input. The cells and
//! lateral weights hold codes (column ids and weights), not embeddings,
//! and are learned in place.
use super::super::math::{dot, winners, Centre, Code};
use super::super::provisional::{approach, Observed, Shares};
use super::super::recent::Recent;
use super::Sparse;

fn column_id(index: usize) -> u32 {
    u32::try_from(index).expect("columns are bounded far below u32::MAX")
}

/// The `active` columns of `feed` (`dimensions` per row) that best overlap
/// `embedding` placed by `centre`.
pub(super) fn code_in(
    feed: &[f32],
    centre: &Centre,
    dimensions: usize,
    embedding: &[f32],
    active: usize,
) -> Code {
    let placed = centre.place(embedding);
    let rows = feed.chunks(dimensions).enumerate();
    let overlaps = rows.map(|(column, row)| (column_id(column), dot(row, &placed)));
    winners(overlaps.collect(), active)
}

/// The live centre and columns and what each moved with since it was last
/// published. Memory only.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Live {
    pub(super) centre: Centre,
    pub(super) feed: Vec<f32>,
    pub(super) centre_inputs: Observed,
    columns: Vec<Shares>,
    /// The recent inputs: which are new, and what may be published.
    pub(super) recent: Recent,
}

impl Live {
    /// Live copies of the published centre and columns, nothing provisional.
    pub(super) fn of(centre: &Centre, feed: &[f32], units: usize) -> Self {
        Self {
            centre: centre.clone(),
            feed: feed.to_vec(),
            centre_inputs: Observed::default(),
            columns: vec![Shares::default(); units],
            recent: Recent::default(),
        }
    }

    /// Winning columns move toward the placed embedding (rate = feed rate *
    /// the column's weight in the code), return to unit length, and record
    /// the share `print` took; a column the embedding is at already
    /// (`provisional::ALREADY_THERE`), or that `print` moved since it was
    /// last published, does not move.
    pub(super) fn win(&mut self, placed: &[f32], code: &Code, feed_rate: f32, print: u64) {
        let dimensions = placed.len();
        for &(unit, weight) in code {
            if self.columns[unit as usize].holds(print) {
                continue;
            }
            let at = unit as usize * dimensions;
            let row = &mut self.feed[at..at + dimensions];
            if let Some(step) = approach(row, placed, feed_rate * weight) {
                self.columns[unit as usize].moved_to_input(step, print);
            }
        }
    }
}

impl Sparse {
    /// The published centre and columns follow the live ones that moved
    /// with enough inputs, when what they would serve is apart from the
    /// recent inputs (`super::super::recent`).
    pub(super) fn publish(&mut self) {
        let Some(live) = self.live.as_deref_mut() else {
            return;
        };
        let dimensions = self.config.dimensions;
        let shown = self.feed.chunks(dimensions);
        let centre_ready = live.centre_inputs.ready();
        if centre_ready && live.recent.centre_apart(&live.centre, shown) {
            self.centre = live.centre.clone();
            live.centre_inputs.clear();
        }
        let rows = self
            .feed
            .chunks_mut(dimensions)
            .zip(live.feed.chunks(dimensions));
        let (centre, recent) = (&self.centre, &live.recent);
        let passes = |row: &[f32]| recent.apart(&centre.render(row.to_vec()));
        for ((shown, moved), inputs) in rows.zip(&mut live.columns) {
            if inputs.ready() && passes(moved) {
                shown.copy_from_slice(moved);
                inputs.clear();
            }
        }
    }
}
