//! Columns: k-winners codes by the published columns, the lateral context
//! trace and its Hebbian updates (the columns' own moves: `live`).
use super::super::math::{add_rows, strongest, Code};
use super::live::code_in;
use super::Sparse;

fn unit_id(index: usize) -> u32 {
    u32::try_from(index).expect("columns are bounded far below u32::MAX")
}

impl Sparse {
    /// The no-context input of every cell's context weights.
    pub(super) fn no_context(&self) -> u32 {
        unit_id(self.config.units)
    }

    /// The code of `embedding` by the published centre and columns.
    pub(super) fn code_of(&self, embedding: &[f32]) -> Code {
        let (dimensions, active) = (self.config.dimensions, self.config.active);
        code_in(&self.feed, &self.centre, dimensions, embedding, active)
    }
}

impl Sparse {
    /// `trace + one lateral step`, scaled by `persistence`, plus each item's
    /// code, the `active` strongest kept. Empty: the no-context input alone.
    pub(super) fn trace(&self, sequence: &[Code]) -> Code {
        if sequence.is_empty() {
            return vec![(self.no_context(), 1.0)];
        }
        let units = self.config.units;
        let mut trace: Code = Vec::new();
        for code in sequence {
            let mut carried = trace.clone();
            for &(unit, weight) in &trace {
                let row = &self.lateral[unit as usize * units..(unit as usize + 1) * units];
                let row: Code = row
                    .iter()
                    .enumerate()
                    .filter(|(_, &w)| w != 0.0)
                    .map(|(j, &w)| (unit_id(j), w))
                    .collect();
                carried = add_rows(&carried, &row, weight);
            }
            let carried = strongest(carried, usize::MAX);
            let kept: Code = carried
                .into_iter()
                .map(|(u, w)| (u, w * self.config.persistence))
                .collect();
            trace = strongest(add_rows(&kept, code, 1.0), self.config.active);
        }
        trace
    }
}

impl Sparse {
    /// Each context item's columns learn the next item's columns (decaying
    /// Hebbian on a dense row).
    pub(super) fn recur(&mut self, sequence: &[Code]) {
        let units = self.config.units;
        for window in sequence.windows(2) {
            for &(unit, weight) in &window[0] {
                let rate = self.config.learning_rate * weight;
                let row = &mut self.lateral[unit as usize * units..(unit as usize + 1) * units];
                hebbian_dense(row, &window[1], rate);
            }
        }
    }
}

/// `row <- (1 - rate) row + rate post` on a dense row.
pub(super) fn hebbian_dense(row: &mut [f32], post: &Code, rate: f32) {
    row.iter_mut().for_each(|weight| *weight *= 1.0 - rate);
    for &(unit, weight) in post {
        row[unit as usize] += rate * weight;
    }
}
