//! Cells: the context selects one cell per active column; that cell's
//! output weights are what the column leads to under this context.
use super::super::math::{dense, dot, merge_codes, norm, normalize, Code};
use super::super::provisional::{fingerprint, PUBLISH_AFTER};
use super::super::recent::{Admitted, SAME_INPUT};
use super::super::{event_embeddings, Event, RelationMode};
use super::columns::hebbian_dense;
use super::live::{code_in, Live};
use super::Sparse;

impl Sparse {
    fn context_row(&self, cell: usize) -> &[f32] {
        let width = self.config.units + 1;
        &self.cell_context[cell * width..(cell + 1) * width]
    }

    fn output_row(&self, cell: usize) -> &[f32] {
        let width = self.config.units;
        &self.cell_output[cell * width..(cell + 1) * width]
    }

    /// Cosine of the cell's context weights to the (unit-length) trace.
    fn match_score(&self, cell: usize, trace: &Code) -> f32 {
        let row = self.context_row(cell);
        let length = norm(row);
        if length == 0.0 {
            return 0.0;
        }
        let overlap: f32 = trace
            .iter()
            .map(|&(unit, weight)| weight * row[unit as usize])
            .sum();
        overlap / length
    }

    /// The column's best-matching cell (ties: the lower cell) and its score.
    fn select(&self, column: u32, trace: &Code) -> (usize, f32) {
        let first = column as usize * self.config.cells;
        let scored =
            (first..first + self.config.cells).map(|cell| (cell, self.match_score(cell, trace)));
        let best = scored.max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
        best.expect("every column has cells")
    }

    /// In learning: the best cell, or a fresh one when the best matches
    /// below `match_floor` and the column still has an unused cell.
    fn choose(&self, column: u32, trace: &Code) -> usize {
        let (best, score) = self.select(column, trace);
        if score >= self.config.match_floor {
            return best;
        }
        let first = column as usize * self.config.cells;
        let fresh = (first..first + self.config.cells).find(|&cell| self.cell_use[cell] == 0);
        fresh.unwrap_or(best)
    }
}

/// Non-own sparse relation values together with mode, support, strength and input cosine.
pub(super) struct SparseRelated {
    pub(super) values: Vec<f32>,
    pub(super) mode: RelationMode,
    pub(super) support: u32,
    pub(super) strength: f64,
    pub(super) input_cosine: f64,
}

fn row_beyond(row: &[f32], own: &Code) -> bool {
    row.iter()
        .enumerate()
        .any(|(unit, &weight)| weight > 0.0 && !own.iter().any(|&(id, _)| id as usize == unit))
}

impl Sparse {
    /// What the selected cells' output weights lead to for the input's
    /// columns under the context's trace, the input's code, backing cell
    /// support and whether a non-empty context trace matched.
    fn predict_with_support(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> (Vec<f32>, Code, u32, bool) {
        let sequence: Vec<Code> = context.iter().map(|item| self.code_of(item)).collect();
        let trace = self.trace(&sequence);
        let input_code = self.code_of(input);
        let has_context = !sequence.is_empty() && trace != [(self.no_context(), 1.0)];
        let mut values = vec![0.0f32; self.config.units];
        let mut support = 0u32;
        for &(column, weight) in &input_code {
            let (cell, score) = self.select(column, &trace);
            let gain = weight * score.max(0.0);
            if gain <= 0.0 {
                continue;
            }
            let row = self.output_row(cell);
            values
                .iter_mut()
                .zip(row)
                .for_each(|(value, &w)| *value += gain * w);
            if row_beyond(row, &input_code) {
                support = support.max(self.cell_use[cell]);
            }
        }
        (values, input_code, support, has_context)
    }

    /// What the selected cells' output weights lead to for the input's
    /// columns under the context's trace, and the input's code.
    fn predict(&self, input: &[f32], context: &[&[f32]]) -> (Vec<f32>, Code) {
        let (values, input_code, _, _) = self.predict_with_support(input, context);
        (values, input_code)
    }
}

impl Sparse {
    fn input_cosine(&self, input: &[f32], code: &Code) -> f64 {
        let dimensions = self.config.dimensions;
        code.iter()
            .filter_map(|&(column, _)| {
                let row = self.feed.chunks(dimensions).nth(column as usize)?;
                let rendered = self.centre.render(row.to_vec());
                Some(f64::from(dot(input, &rendered)).clamp(-1.0, 1.0))
            })
            .fold(None, |best: Option<f64>, cos| {
                Some(best.map_or(cos, |prev| prev.max(cos)))
            })
            .unwrap_or(0.0)
    }
}

impl Sparse {
    /// The prediction alone, the input's own winning columns left out,
    /// together with mode, support count, strength and input cosine;
    /// `None` when nothing is left.
    pub(super) fn related_evidence(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Option<SparseRelated> {
        let (prediction, input_code, support, has_context) =
            self.predict_with_support(input, context);
        let values = super::super::without_own(prediction, &input_code)?;
        let strength: f64 = values.iter().map(|&value| f64::from(value)).sum();
        let input_cosine = self.input_cosine(input, &input_code);
        let mode = if has_context && support >= PUBLISH_AFTER as u32 {
            RelationMode::Contextual
        } else {
            RelationMode::Covered
        };
        Some(SparseRelated {
            values,
            mode,
            support,
            strength,
            input_cosine,
        })
    }

    /// The activation values for a checked call.
    pub(super) fn respond(&self, input: &[f32], context: &[&[f32]]) -> Vec<f32> {
        let units = self.config.units;
        let (mut values, input_code) = self.predict(input, context);
        normalize(&mut values);
        let own = dense(&input_code, units);
        values
            .iter_mut()
            .zip(&own)
            .for_each(|(value, &share)| *value += self.config.input_share * share);
        values
    }
}

/// One event's codes by the live columns: the context sequence, the input,
/// and the merged code of the used items other than the input itself again
/// (an item within `SAME_INPUT` of the input's direction is the input and
/// relates nothing), wherever they lie.
struct Coded {
    sequence: Vec<Code>,
    input: Code,
    related: Code,
}

impl Live {
    /// Every new embedding of the event (not a recent input or a copy of
    /// one: `super::super::recent`) moves the live centre; then every
    /// embedding, under the fingerprint that stands for it, moves the live
    /// columns it wins.
    fn observe(&mut self, event: &Event, feed_rate: f32, active: usize) {
        let embeddings: Vec<&[f32]> = event_embeddings(event).collect();
        let admitted: Vec<Admitted> = (embeddings.iter())
            .map(|embedding| self.recent.admit(embedding, fingerprint(embedding)))
            .collect();
        for (&embedding, admitted) in embeddings.iter().zip(&admitted) {
            if admitted.new {
                self.centre.observe(embedding);
                self.centre_inputs.observe(embedding, admitted.print);
            }
        }
        let dimensions = self.centre.mean.len();
        for (&embedding, admitted) in embeddings.iter().zip(&admitted) {
            let placed = self.centre.place(embedding);
            let code = code_in(&self.feed, &self.centre, dimensions, embedding, active);
            self.win(&placed, &code, feed_rate, admitted.print);
        }
    }

    fn coded(&self, event: &Event, active: usize) -> Coded {
        let dimensions = self.centre.mean.len();
        let code = |item: &[f32]| code_in(&self.feed, &self.centre, dimensions, item, active);
        let other = |item: &&&[f32]| dot(item, event.input) < SAME_INPUT;
        let apart: Vec<Code> = (event.used.iter().filter(other))
            .map(|item| code(item))
            .filter(|item| !item.is_empty())
            .collect();
        Coded {
            sequence: event.context.iter().map(|item| code(item)).collect(),
            input: code(event.input),
            related: merge_codes(&apart),
        }
    }
}

impl Sparse {
    /// One checked event: the live centre and columns move and code the
    /// event, the cells and lateral weights learn its codes (the cells only
    /// when something other than the input itself was used), then whatever has moved
    /// with enough distinct inputs is published.
    pub(super) fn absorb(&mut self, event: &Event) {
        self.events += 1;
        let (units, active) = (self.config.units, self.config.active);
        let (published, feed) = (&self.centre, &self.feed);
        let live = (self.live).get_or_insert_with(|| Box::new(Live::of(published, feed, units)));
        live.observe(event, self.config.feed_rate, active);
        let coded = live.coded(event, active);
        let trace = self.trace(&coded.sequence);
        self.recur(&coded.sequence);
        if !coded.related.is_empty() {
            self.teach_cells(&coded.input, &trace, &coded.related);
        }
        self.publish();
    }

    fn teach_cells(&mut self, input: &Code, trace: &Code, used: &Code) {
        let (context_width, output_width) = (self.config.units + 1, self.config.units);
        for &(column, weight) in input {
            let cell = self.choose(column, trace);
            let rate = self.config.learning_rate * weight;
            let context = &mut self.cell_context[cell * context_width..(cell + 1) * context_width];
            hebbian_dense(context, trace, rate);
            let output = &mut self.cell_output[cell * output_width..(cell + 1) * output_width];
            hebbian_dense(output, used, rate);
            self.cell_use[cell] = self.cell_use[cell].saturating_add(1);
        }
    }
}
