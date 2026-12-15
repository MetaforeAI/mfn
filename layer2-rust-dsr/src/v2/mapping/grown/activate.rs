//! Reading a grown mapping: the context trace, the gated prediction and the
//! activation vector. Nothing here writes.
use super::super::math::{accumulate, dense, dot, normalize, strongest, Code};
use super::super::provisional::PUBLISH_AFTER;
use super::super::RelationMode;
use super::links::{FeedRow, NO_CONTEXT};
use super::Core;
use std::collections::{BTreeMap, BTreeSet};

/// Teaching-side near likeness floor for uncovered inputs/used items.
pub(crate) const RHO_NEAR: f32 = 0.1;

/// Read-side minimum centred cosine for an uncovered cue to read through a
/// nearby unit without penalizing mature high-win units.
pub(super) const NEAR_CENTRED_COS: f32 = 0.15;

/// Minimum post-specificity focused peak prediction required for an uncovered
/// cue read through near units to answer (blocks diffuse/shuffled rows while
/// passing multi-unit near codes and overlapping/1-neighbour Hebbian rows).
pub(super) const NEAR_FOCUSED_MIN: f32 = 0.06;

/// Minimum share of post-specificity predicted mass lying outside `own` for
/// an uncovered near cue to answer (blocks self-cluster spillover past
/// `code_width` while passing true cross-concept relations).
pub(super) const NEAR_NON_OWN_SHARE: f32 = 0.50;

/// Fewest teaching updates a contextual feed-forward row must hold before
/// it blends with the unconditional row.
pub(crate) const CONTEXT_SUPPORT: u32 = PUBLISH_AFTER as u32;

impl Core {
    /// The covered code: what the activation, the context trace and the unit
    /// updates read; the relation readout, and the links a learn makes between
    /// an input and its used items, fall back to the near units of an
    /// embedding no unit covers (`near_code_of`).
    pub(super) fn code_of(&self, embedding: &[f32]) -> Code {
        self.units.covered_code(
            &self.centre.place(embedding),
            self.config.code_width,
            self.config.rho_birth,
        )
    }

    /// The covered code, or, when no unit covers `embedding`, the code of the
    /// units at likeness `RHO_NEAR` or more to it; and whether it is the latter.
    pub(super) fn near_code_of(&self, embedding: &[f32]) -> (Code, bool) {
        let code = self.code_of(embedding);
        if !code.is_empty() {
            return (code, false);
        }
        let placed = self.centre.place(embedding);
        let near = (self.units).covered_code(&placed, self.config.code_width, RHO_NEAR);
        (near, true)
    }

    /// Read-side near fallback: covered units first, else units whose centred
    /// cosine reaches `NEAR_CENTRED_COS`.
    fn read_near_code_of(&self, embedding: &[f32]) -> (Code, bool) {
        let code = self.code_of(embedding);
        if !code.is_empty() {
            return (code, false);
        }
        let placed = self.centre.place(embedding);
        let near = self
            .units
            .near_code(&placed, self.config.code_width, NEAR_CENTRED_COS);
        (near, true)
    }
}

impl Core {
    /// Context is an activation set, not a temporal sequence (that belongs to L4).
    /// Per-unit maximum over context codes is order- and duplicate-independent.
    pub(super) fn trace(&self, sequence: &[Code]) -> Code {
        if sequence.is_empty() {
            return vec![(NO_CONTEXT, 1.0)];
        }
        let mut max_per_unit: BTreeMap<u32, f32> = BTreeMap::new();
        for code in sequence {
            for &(unit, weight) in code {
                max_per_unit
                    .entry(unit)
                    .and_modify(|best| *best = best.max(weight))
                    .or_insert(weight);
            }
        }
        let merged: Code = max_per_unit.into_iter().collect();
        let trace = strongest(merged, self.config.code_width);
        if trace.is_empty() {
            vec![(NO_CONTEXT, 1.0)]
        } else {
            trace
        }
    }
}

/// Prediction values together with the contributing row keys.
struct Predicted {
    values: Vec<f32>,
    unconditional_rows: BTreeSet<(u32, u32)>,
    contextual_rows: BTreeSet<(u32, u32)>,
    borrowed_rows: BTreeSet<(u32, u32)>,
}

/// Non-own relation values together with mode, support count, focused strength
/// and best raw cosine between the input and the matched units' rendered centres.
#[derive(Debug, PartialEq)]
pub(super) struct RelatedValues {
    pub(super) values: Vec<f32>,
    pub(super) mode: RelationMode,
    pub(super) support: u32,
    pub(super) strength: f64,
    pub(super) input_cosine: f64,
}

/// Contextual blend weight once a contextual row reaches `CONTEXT_SUPPORT`.
fn context_blend(support: u32) -> f32 {
    let sup = support as f32;
    sup / (sup + CONTEXT_SUPPORT as f32)
}

/// Whether `row` carries positive weight on at least one unit outside `own`.
fn contributes_beyond(row: &FeedRow, own: &Code) -> bool {
    row.weights
        .iter()
        .any(|&(unit, weight)| weight > 0.0 && !own.iter().any(|&(id, _)| id == unit))
}

fn record_row(
    values: &mut [f32],
    rows: &mut BTreeSet<(u32, u32)>,
    key: (u32, u32),
    row: &FeedRow,
    scale: f32,
    own: &Code,
) {
    accumulate(values, &row.weights, scale);
    if contributes_beyond(row, own) {
        rows.insert(key);
    }
}

impl Predicted {
    fn add_unconditional(&mut self, key: (u32, u32), row: &FeedRow, scale: f32, own: &Code) {
        record_row(
            &mut self.values,
            &mut self.unconditional_rows,
            key,
            row,
            scale,
            own,
        );
    }

    fn add_contextual(&mut self, key: (u32, u32), row: &FeedRow, scale: f32, own: &Code) {
        record_row(
            &mut self.values,
            &mut self.contextual_rows,
            key,
            row,
            scale,
            own,
        );
    }

    fn add_borrowed(&mut self, key: (u32, u32), row: &FeedRow, scale: f32, own: &Code) {
        record_row(
            &mut self.values,
            &mut self.borrowed_rows,
            key,
            row,
            scale,
            own,
        );
    }
}

impl Core {
    /// What the rows predict ([`Core::raw_prediction`]), each unit's value
    /// divided by how widely it is spread ([`Core::specific`]).
    fn predict(&self, trace: &Code, input: &Code, length: usize) -> Vec<f32> {
        let mut predicted = self.raw_prediction(trace, input, length);
        self.specific(&mut predicted.values);
        predicted.values
    }

    /// L1-normalized sum over (context unit, input unit) pairs of
    /// `(h_i / ||h||_1) * a_k * row(i, k)`, blending a contextual row into the
    /// unconditional row only once its support reaches `CONTEXT_SUPPORT`, plus
    /// optional affinity borrowing. Normalizing by `||h||_1` prevents multi-unit
    /// context traces from inflating unconditional fallback rows.
    fn raw_prediction(&self, trace: &Code, input: &Code, length: usize) -> Predicted {
        let mut out = Predicted {
            values: vec![0.0f32; length],
            unconditional_rows: BTreeSet::new(),
            contextual_rows: BTreeSet::new(),
            borrowed_rows: BTreeSet::new(),
        };
        let trace_l1: f32 = trace.iter().map(|&(_, weight)| weight).sum();
        let trace_norm = if trace_l1 > 0.0 { 1.0 / trace_l1 } else { 1.0 };
        for &(context_unit, context_weight) in trace {
            let scaled_context = context_weight * trace_norm;
            for &(input_unit, input_weight) in input {
                let weight = scaled_context * input_weight;
                self.predict_pair(&mut out, (context_unit, input_unit), weight, input);
            }
        }
        out
    }
}

impl Core {
    fn predict_pair(
        &self,
        out: &mut Predicted,
        (context_unit, input_unit): (u32, u32),
        weight: f32,
        input: &Code,
    ) {
        let u_key = (NO_CONTEXT, input_unit);
        let c_key = (context_unit, input_unit);
        let unconditional = self
            .links
            .feed_forward
            .get(&u_key)
            .filter(|row| mass(&row.weights) > 0.0);
        let contextual = (context_unit != NO_CONTEXT)
            .then(|| self.links.feed_forward.get(&c_key))
            .flatten()
            .filter(|row| row.support >= CONTEXT_SUPPORT && mass(&row.weights) > 0.0);
        match (unconditional, contextual) {
            (Some(u_row), Some(c_row)) => {
                let alpha = context_blend(c_row.support);
                out.add_unconditional(u_key, u_row, weight * (1.0 - alpha), input);
                out.add_contextual(c_key, c_row, weight * alpha, input);
            }
            (None, Some(c_row)) => out.add_contextual(c_key, c_row, weight, input),
            (Some(u_row), None) => out.add_unconditional(u_key, u_row, weight, input),
            (None, None) => {}
        }
        let shortfall = 1.0 - contextual.map_or(0.0, |row| mass(&row.weights));
        if self.config.borrow > 0.0 && shortfall > 0.0 {
            let scale = self.config.borrow * shortfall * weight;
            self.borrowed(out, c_key, scale, input);
        }
    }
}

impl Core {
    /// Each predicted unit's value divided by the number of unconditional
    /// `(NO_CONTEXT, input)` feed-forward rows it is spread over (skipping
    /// self-entries `unit == input`), counted by weight (`(sum w)^2 / sum w^2`).
    fn specific(&self, prediction: &mut [f32]) {
        let mut sums = vec![(0.0f32, 0.0f32); prediction.len()];
        let unconditional = self
            .links
            .feed_forward
            .iter()
            .filter(|(&(context, _), _)| context == NO_CONTEXT);
        for (&(_, input), row) in unconditional {
            for &(unit, weight) in row.weights.iter().filter(|&&(unit, _)| unit != input) {
                if let Some((sum, squares)) = sums.get_mut(unit as usize) {
                    *sum += weight;
                    *squares += weight * weight;
                }
            }
        }
        for (value, &(sum, squares)) in prediction.iter_mut().zip(&sums) {
            let spread = if squares > 0.0 {
                sum * sum / squares
            } else {
                0.0
            };
            if spread.is_finite() && spread > 0.0 {
                *value /= spread;
            }
        }
    }
}

impl Core {
    /// Adds `scale * pull * row` for the pairs the pair's units are
    /// attracted to: (context unit, k') for each k' the input unit pulls,
    /// and (i', input unit) for each i' the context unit pulls.
    fn borrowed(
        &self,
        out: &mut Predicted,
        (context_unit, input_unit): (u32, u32),
        scale: f32,
        input: &Code,
    ) {
        let feed = &self.links.feed_forward;
        let pulls = |unit: u32| {
            self.links
                .affinity
                .get(&unit)
                .map_or(&[][..], Vec::as_slice)
        };
        for &(other, pull) in pulls(input_unit) {
            let key = (context_unit, other);
            if let Some(row) = feed.get(&key) {
                out.add_borrowed(key, row, scale * pull, input);
            }
        }
        for &(other, pull) in pulls(context_unit) {
            let key = (other, input_unit);
            if let Some(row) = feed.get(&key) {
                out.add_borrowed(key, row, scale * pull, input);
            }
        }
    }
}

/// A row's total weight, summed in unit order.
fn mass(row: &Code) -> f32 {
    row.iter().map(|&(_, weight)| weight).sum()
}

impl Core {
    /// `values + spread * gravity(values)`.
    fn spread(&self, values: &[f32]) -> Vec<f32> {
        let mut out = values.to_vec();
        for (unit, &value) in values.iter().enumerate() {
            let row = u32::try_from(unit)
                .ok()
                .and_then(|id| self.links.gravity.get(&id));
            if let (Some(row), true) = (row, value != 0.0) {
                accumulate(&mut out, row, self.config.spread * value);
            }
        }
        out
    }

    /// The activation values for a checked call.
    pub(super) fn respond(&self, input: &[f32], context: &[&[f32]]) -> Vec<f32> {
        let length = self.units.slots.len();
        let sequence: Vec<Code> = context.iter().map(|item| self.code_of(item)).collect();
        let input_code = self.code_of(input);
        let mut values = self.predict(&self.trace(&sequence), &input_code, length);
        normalize(&mut values);
        let own = dense(&input_code, length);
        for (value, &share) in values.iter_mut().zip(&own) {
            *value += self.config.input_share * share;
        }
        self.spread(&values)
    }
}

impl Core {
    fn sum_support(&self, keys: &BTreeSet<(u32, u32)>) -> u32 {
        keys.iter().fold(0u32, |total, key| {
            let support = self
                .links
                .feed_forward
                .get(key)
                .map_or(0, |row| row.support);
            total.saturating_add(support)
        })
    }

    /// Best raw cosine `dot(input, centre.render(u.centre))` across winning
    /// units in `code`; `0.0` when `code` is empty.
    fn input_cosine(&self, input: &[f32], code: &Code) -> f64 {
        code.iter()
            .filter_map(|&(slot, _)| {
                let unit = self.units.slots.get(slot as usize)?.as_ref()?;
                let rendered = self.centre.render(unit.centre.clone());
                Some(f64::from(dot(input, &rendered)).clamp(-1.0, 1.0))
            })
            .fold(None, |best: Option<f64>, cos| {
                Some(best.map_or(cos, |prev| prev.max(cos)))
            })
            .unwrap_or(0.0)
    }
}

impl Core {
    /// Learned prediction without input share, gravity or own winning units;
    /// uncovered cues use `read_near_code_of` and require `NEAR_FOCUSED_MIN`.
    pub(super) fn related_evidence(
        &self,
        input: &[f32],
        context: &[&[f32]],
    ) -> Option<RelatedValues> {
        let length = self.units.slots.len();
        let sequence: Vec<Code> = context.iter().map(|item| self.code_of(item)).collect();
        let (input_code, near) = self.read_near_code_of(input);
        let mut predicted = self.raw_prediction(&self.trace(&sequence), &input_code, length);
        self.specific(&mut predicted.values);
        let total_predicted: f32 = predicted.values.iter().copied().filter(|&v| v > 0.0).sum();
        let values = super::super::without_own(predicted.values, &input_code)?;
        let focused = focused_strength(&values);
        if near
            && (focused < NEAR_FOCUSED_MIN
                || non_own_share(total_predicted, &values) < NEAR_NON_OWN_SHARE)
        {
            return None;
        }
        let input_cosine = self.input_cosine(input, &input_code);
        let contextual = !predicted.contextual_rows.is_empty();
        let mode = if contextual {
            RelationMode::Contextual
        } else if near {
            RelationMode::Near
        } else {
            RelationMode::Covered
        };
        let support = if contextual {
            self.sum_support(&predicted.contextual_rows)
        } else {
            let base = self.sum_support(&predicted.unconditional_rows);
            if base > 0 {
                base
            } else {
                self.sum_support(&predicted.borrowed_rows)
            }
        };
        Some(RelatedValues {
            values,
            mode,
            support,
            strength: f64::from(focused),
            input_cosine,
        })
    }
}

/// Strongest single-unit positive prediction after specificity scaling.
fn focused_strength(values: &[f32]) -> f32 {
    values.iter().copied().fold(0.0_f32, f32::max)
}

/// Share of positive predicted mass carried by units outside `own`.
fn non_own_share(total_predicted: f32, values: &[f32]) -> f32 {
    if total_predicted <= 0.0 {
        return 0.0;
    }
    let beyond: f32 = values.iter().copied().filter(|&v| v > 0.0).sum();
    beyond / total_predicted
}

#[cfg(test)]
#[path = "activate_tests.rs"]
mod tests;
