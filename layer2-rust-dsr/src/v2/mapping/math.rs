//! Arithmetic shared by the variants: fixed-order dot products, the space's
//! running centre, k-winners-take-all codes and decaying Hebbian rows. Only
//! `+ - * /` and `sqrt`, so every result is correctly rounded IEEE-754.

/// A sparse code: (unit, weight) pairs, unit ascending, weights L2-normalised.
pub(crate) type Code = Vec<(u32, f32)>;

/// Dot product over eight fixed lanes combined in a fixed tree, so the sum
/// order (and so every bit) does not depend on the compiler's choices.
pub(crate) fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut lanes = [0.0f32; 8];
    let chunks = a.len().min(b.len()) / 8;
    for chunk in 0..chunks {
        let base = chunk * 8;
        for (lane, total) in lanes.iter_mut().enumerate() {
            *total += a[base + lane] * b[base + lane];
        }
    }
    let mut tail = 0.0f32;
    for index in chunks * 8..a.len().min(b.len()) {
        tail += a[index] * b[index];
    }
    let quads = [
        lanes[0] + lanes[4],
        lanes[1] + lanes[5],
        lanes[2] + lanes[6],
        lanes[3] + lanes[7],
    ];
    (quads[0] + quads[2]) + (quads[1] + quads[3]) + tail
}

pub(crate) fn norm(values: &[f32]) -> f32 {
    dot(values, values).sqrt()
}

/// Scales `values` to unit length in place and returns the length it had;
/// an all-zero vector stays zero.
pub(crate) fn normalize(values: &mut [f32]) -> f32 {
    let length = norm(values);
    if length > 0.0 {
        values.iter_mut().for_each(|value| *value /= length);
    }
    length
}

/// Cosine of two equal-length vectors; 0 when either is all zero.
pub(crate) fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let denominator = norm(a) * norm(b);
    if denominator > 0.0 {
        dot(a, b) / denominator
    } else {
        0.0
    }
}

/// The shortest rest `Centre::orient` keeps of a unit direction once its
/// share along the mean is removed (the sine of its angle to the mean).
const ORIENT_FLOOR: f32 = 1e-4;

/// The running mean of every embedding the mapping has learned from: a
/// statistic of the space, not of any memory. Inputs are compared after it
/// is subtracted, because embedders share a large common direction.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Centre {
    pub(crate) mean: Vec<f32>,
    pub(crate) count: u64,
}

impl Centre {
    pub(crate) fn new(dimensions: usize) -> Self {
        Self {
            mean: vec![0.0; dimensions],
            count: 0,
        }
    }

    pub(crate) fn observe(&mut self, embedding: &[f32]) {
        self.count += 1;
        let rate = 1.0 / self.count as f32;
        for (mean, &value) in self.mean.iter_mut().zip(embedding) {
            *mean += (value - *mean) * rate;
        }
    }

    /// `embedding` minus the centre, at unit length.
    pub(crate) fn place(&self, embedding: &[f32]) -> Vec<f32> {
        let mut placed: Vec<f32> = embedding
            .iter()
            .zip(&self.mean)
            .map(|(&value, &mean)| value - mean)
            .collect();
        normalize(&mut placed);
        placed
    }

    /// A unit `direction` of the centred space rendered back into the
    /// space the embeddings came from: `normalize(mean + spread * direction)`,
    /// where `spread = sqrt(max(0, 1 - |mean|^2))` is the root-mean-square
    /// distance of a unit-length embedding from the centre (for unit
    /// embeddings with mean `m`, E|x - m|^2 = 1 - |m|^2). So the result sits
    /// where a typical embedding in that direction would, and its cosine to
    /// a raw unit embedding is on the scale of two embeddings' cosine. An
    /// all-zero direction stays zero: the mean alone points at nothing.
    pub(crate) fn render(&self, mut direction: Vec<f32>) -> Vec<f32> {
        if direction.iter().all(|&value| value == 0.0) {
            return direction;
        }
        let spread = (1.0 - dot(&self.mean, &self.mean)).max(0.0).sqrt();
        for (value, &mean) in direction.iter_mut().zip(&self.mean) {
            let scaled = spread * *value;
            *value = mean + scaled;
        }
        normalize(&mut direction);
        direction
    }
}

impl Centre {
    /// A unit `direction` of the centred space as a pattern of the pool's
    /// space that is orthogonal to the centre: `direction` with its share
    /// along the mean removed, at unit length. A unit-length embedding `v`
    /// then has `v . pattern = (v - mean) . pattern`: plain cosine to it
    /// ranks embeddings by how far they lie from the centre along the
    /// direction, and no embedding gains from being near the mean (near
    /// whatever was learned most). Zero stays zero, and so does a direction
    /// within `ORIENT_FLOOR` of the mean's (its rest is rounding noise).
    pub(crate) fn orient(&self, mut direction: Vec<f32>) -> Vec<f32> {
        let length = norm(&self.mean);
        if length > 0.0 {
            let along = dot(&direction, &self.mean) / length;
            let mean = self.mean.iter().map(|&value| value / length);
            direction
                .iter_mut()
                .zip(mean)
                .for_each(|(value, unit)| *value -= along * unit);
        }
        // What is left of a direction (nearly) along the mean is rounding
        // noise, not a direction: below this length it is none.
        if norm(&direction) < ORIENT_FLOOR {
            return vec![0.0; direction.len()];
        }
        normalize(&mut direction);
        direction
    }
}

/// k-winners-take-all over `scores` (unit, score): the `k` highest (ties to
/// the lower unit), each weighted by its margin over the best loser (or over
/// zero when there is none), L2-normalised, unit ascending.
pub(crate) fn winners(mut scores: Vec<(u32, f32)>, k: usize) -> Code {
    scores.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let floor = scores.get(k).map_or(0.0, |&(_, score)| score);
    let mut code: Code = scores
        .into_iter()
        .take(k)
        .map(|(unit, score)| (unit, score - floor))
        .filter(|&(_, weight)| weight > 0.0)
        .collect();
    code.sort_by_key(|&(unit, _)| unit);
    normalize_code(&mut code);
    code
}

pub(crate) fn normalize_code(code: &mut Code) {
    let length = code
        .iter()
        .map(|&(_, weight)| weight * weight)
        .sum::<f32>()
        .sqrt();
    if length > 0.0 {
        code.iter_mut().for_each(|(_, weight)| *weight /= length);
    }
}

/// Sum of codes (unit ascending), L2-normalised.
pub(crate) fn merge_codes(codes: &[Code]) -> Code {
    let mut merged: Code = Vec::new();
    for code in codes {
        merged = add_rows(&merged, code, 1.0);
    }
    normalize_code(&mut merged);
    merged
}

/// `a + scale * b` for unit-ascending sparse rows.
pub(crate) fn add_rows(a: &[(u32, f32)], b: &[(u32, f32)], scale: f32) -> Code {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let take_a = j == b.len() || (i < a.len() && a[i].0 < b[j].0);
        let take_b = i == a.len() || (j < b.len() && b[j].0 < a[i].0);
        if take_a {
            out.push(a[i]);
            i += 1;
        } else if take_b {
            out.push((b[j].0, scale * b[j].1));
            j += 1;
        } else {
            out.push((a[i].0, a[i].1 + scale * b[j].1));
            i += 1;
            j += 1;
        }
    }
    out
}

/// One decaying Hebbian step on a sparse row: `row <- (1 - rate) row + rate
/// target`, keeping the `cap` strongest entries (ties to the lower unit).
pub(crate) fn hebbian(row: &[(u32, f32)], target: &[(u32, f32)], rate: f32, cap: usize) -> Code {
    let decayed: Code = row
        .iter()
        .map(|&(unit, w)| (unit, w * (1.0 - rate)))
        .collect();
    let mut next = add_rows(&decayed, target, rate);
    if next.len() > cap {
        next.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        next.truncate(cap);
        next.sort_by_key(|&(unit, _)| unit);
    }
    next
}

/// Adds `scale * row` into a dense vector.
pub(crate) fn accumulate(dense: &mut [f32], row: &[(u32, f32)], scale: f32) {
    for &(unit, weight) in row {
        dense[unit as usize] += scale * weight;
    }
}

/// The `k` heaviest entries of a code (ties to the lower unit), unit
/// ascending, L2-normalised.
pub(crate) fn strongest(mut code: Code, k: usize) -> Code {
    code.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    code.truncate(k);
    code.retain(|&(_, weight)| weight > 0.0);
    code.sort_by_key(|&(unit, _)| unit);
    normalize_code(&mut code);
    code
}

/// A sparse code spread into a dense vector of `length`.
pub(crate) fn dense(code: &[(u32, f32)], length: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; length];
    accumulate(&mut out, code, 1.0);
    out
}

/// `sum_i weight_i * row_i` over `dimensions`, in the given order, skipping
/// zero weights, at unit length (all zero when every weight is zero).
pub(crate) fn decode<'a>(
    weighted: impl Iterator<Item = (f32, &'a [f32])>,
    dimensions: usize,
) -> Vec<f32> {
    let mut pattern = vec![0.0f32; dimensions];
    for (weight, row) in weighted.filter(|&(weight, _)| weight != 0.0) {
        pattern
            .iter_mut()
            .zip(row)
            .for_each(|(out, &value)| *out += weight * value);
    }
    normalize(&mut pattern);
    pattern
}
