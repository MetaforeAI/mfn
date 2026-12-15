//! Canonical structural signatures for Format-5 shapes.
//! Context vertices are kept in chronological suffix order `0..k` (`k <= 4`),
//! where `k - 1` is the latest context vertex. This yields deterministic O(|E|)
//! signatures with zero IDs, codes, or isomorphism blowup.
use super::{Graph, ShapeError};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Maximum context suffix length indexed by a stored shape.
pub const MAX_SUFFIX_K: usize = 4;
/// Fixed-width binary encoding of `ContextSig`: `len` (1) + `edges` (4).
pub const CONTEXT_KEY_BYTES: usize = 5;
/// Fixed-width binary encoding of `ShapeKey`: `ContextSig` (5) + `attach` (2).
pub const SHAPE_KEY_BYTES: usize = CONTEXT_KEY_BYTES + 2;

/// Canonical structural signature of a `1..=4` vertex chronological context suffix.
/// Pair `(a, b)` with `0 <= a < b < len` maps to `p = b * (b - 1) / 2 + a`:
/// bit `3p` = `then(a -> b)`, `3p + 1` = `then(b -> a)`, `3p + 2` = `together(a, b)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContextSig {
    len: u8,
    edges: u32,
}

/// Canonical attachment signature of one target vertex into a `k`-vertex suffix.
/// For suffix position `i` in `0..k`:
/// bit `3i` = `then(i -> t)`, `3i + 1` = `then(t -> i)`, `3i + 2` = `together(i, t)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AttachSig {
    bits: u16,
}

/// Full structural shape key: a context subgraph plus a target's attachment into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShapeKey {
    pub context: ContextSig,
    pub attach: AttachSig,
}

impl ContextSig {
    /// # Errors
    /// `InvalidContext` unless `len` is `1..=4` and no out-of-range edge bit is set.
    pub fn checked(len: u8, edges: u32) -> Result<Self, ShapeError> {
        let k = usize::from(len);
        if !(1..=MAX_SUFFIX_K).contains(&k) {
            return Err(ShapeError::InvalidContext);
        }
        let width = 3 * k * (k - 1) / 2;
        if edges >> width != 0 {
            return Err(ShapeError::InvalidContext);
        }
        Ok(Self { len, edges })
    }

    /// Extracts the canonical signature of suffix `start..(start + k)`.
    pub fn from_suffix(graph: &Graph, start: u16, k: usize) -> Self {
        let mut edges = 0u32;
        for b in 1..k {
            for a in 0..b {
                let shift = 3 * (b * (b - 1) / 2 + a);
                let u = start + a as u16;
                let v = start + b as u16;
                edges |= u32::from(graph.has_then(u, v)) << shift;
                edges |= u32::from(graph.has_then(v, u)) << (shift + 1);
                edges |= u32::from(graph.has_together(u, v)) << (shift + 2);
            }
        }
        Self {
            len: k as u8,
            edges,
        }
    }
}

impl ContextSig {
    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn edges(&self) -> u32 {
        self.edges
    }

    pub fn key(&self) -> [u8; CONTEXT_KEY_BYTES] {
        let be = self.edges.to_be_bytes();
        [self.len, be[0], be[1], be[2], be[3]]
    }

    /// Parses a leading `ContextSig` key and returns the unread suffix.
    ///
    /// # Errors
    /// `InvalidContext` on short input or invalid length/edge bits.
    pub fn read_key(bytes: &[u8]) -> Result<(Self, &[u8]), ShapeError> {
        let (head, rest) = bytes
            .split_at_checked(CONTEXT_KEY_BYTES)
            .ok_or(ShapeError::InvalidContext)?;
        let edges = u32::from_be_bytes([head[1], head[2], head[3], head[4]]);
        Ok((Self::checked(head[0], edges)?, rest))
    }
}

impl ContextSig {
    /// True if context vertex `pos` has an outgoing `then(pos -> other)` edge inside `self`.
    pub fn has_outgoing_then(&self, pos: usize) -> bool {
        let k = self.len();
        (pos + 1..k).any(|b| ((self.edges >> (3 * (b * (b - 1) / 2 + pos))) & 1) != 0)
            || (0..pos.min(k))
                .any(|a| ((self.edges >> (3 * (pos * (pos - 1) / 2 + a) + 1)) & 1) != 0)
    }

    /// `AttachSig` `together`-bit mask for every frontier leaf in `0..k`
    /// (context vertices with no outgoing `then` edge inside the context).
    pub fn leaf_together_mask(&self, k: usize) -> u16 {
        let mut mask = 0u16;
        for pos in 0..k.min(self.len()).min(MAX_SUFFIX_K) {
            if !self.has_outgoing_then(pos) {
                mask |= 1u16 << (3 * pos + 2);
            }
        }
        mask
    }
}

impl AttachSig {
    /// # Errors
    /// `InvalidAttach` unless `k` is `1..=4`, `bits != 0`, and no bit past `3k` is set.
    pub fn checked(bits: u16, k: usize) -> Result<Self, ShapeError> {
        if !(1..=MAX_SUFFIX_K).contains(&k) || bits == 0 || (u32::from(bits) >> (3 * k)) != 0 {
            return Err(ShapeError::InvalidAttach);
        }
        Ok(Self { bits })
    }

    /// Extracts how `target` attaches to `start..(start + k)`; `None` if unattached.
    pub fn from_target(graph: &Graph, start: u16, k: usize, target: u16) -> Option<Self> {
        let mut bits = 0u16;
        for pos in 0..k {
            let u = start + pos as u16;
            let shift = 3 * pos;
            bits |= u16::from(graph.has_then(u, target)) << shift;
            bits |= u16::from(graph.has_then(target, u)) << (shift + 1);
            bits |= u16::from(graph.has_together(u, target)) << (shift + 2);
        }
        (bits != 0).then_some(Self { bits })
    }
}

impl AttachSig {
    pub fn bits(&self) -> u16 {
        self.bits
    }

    pub fn has_then_from(&self, pos: usize) -> bool {
        pos < MAX_SUFFIX_K && (self.bits >> (3 * pos)) & 1 != 0
    }

    pub fn has_together(&self, pos: usize) -> bool {
        pos < MAX_SUFFIX_K && (self.bits >> (3 * pos + 2)) & 1 != 0
    }

    pub fn only_then_from(&self, pos: usize) -> bool {
        pos < MAX_SUFFIX_K && self.bits == (1u16 << (3 * pos))
    }

    pub fn has_any_then(&self, k: usize) -> bool {
        (0..k.min(MAX_SUFFIX_K)).any(|pos| ((self.bits >> (3 * pos)) & 0b011) != 0)
    }

    pub fn has_any_then_from(&self, k: usize) -> bool {
        (0..k.min(MAX_SUFFIX_K)).any(|pos| self.has_then_from(pos))
    }

    pub fn together_count(&self, k: usize) -> usize {
        (0..k.min(MAX_SUFFIX_K))
            .filter(|&pos| self.has_together(pos))
            .count()
    }
}

impl ShapeKey {
    pub fn key(&self) -> [u8; SHAPE_KEY_BYTES] {
        let ctx = self.context.key();
        let att = self.attach.bits.to_be_bytes();
        [ctx[0], ctx[1], ctx[2], ctx[3], ctx[4], att[0], att[1]]
    }

    /// # Errors
    /// `InvalidContext` or `InvalidAttach` on short or malformed key bytes.
    pub fn read_key(bytes: &[u8]) -> Result<(Self, &[u8]), ShapeError> {
        let (context, rest) = ContextSig::read_key(bytes)?;
        let (tail, rest) = rest.split_at_checked(2).ok_or(ShapeError::InvalidAttach)?;
        let bits = u16::from_be_bytes([tail[0], tail[1]]);
        let attach = AttachSig::checked(bits, context.len())?;
        Ok((Self { context, attach }, rest))
    }
}

/// Derives the human-readable structural shape class directly from attachment geometry.
pub fn classify(k: usize, attach: AttachSig) -> &'static str {
    let last = k.saturating_sub(1);
    let then_last = attach.has_then_from(last);
    let closes_far = k >= 3 && (0..k - 2).any(|pos| attach.has_together(pos));
    if then_last && closes_far {
        return "square";
    }
    let tri_then = k >= 2 && then_last && attach.has_together(k - 2);
    let tri_all = k == 2 && attach.has_together(0) && attach.has_together(1);
    if tri_then || tri_all {
        return "triangle";
    }
    let together = attach.together_count(k);
    if together >= 2 && !then_last {
        return "closure";
    }
    if then_last && together == 0 && attach.only_then_from(last) {
        return "chain";
    }
    "branch"
}

/// True for closed geometric shapes (`square`, `triangle`, `closure`).
pub fn has_closure(kind: &str) -> bool {
    matches!(kind, "square" | "triangle" | "closure")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextParts {
    len: u8,
    edges: u32,
}

impl Serialize for ContextSig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ContextParts {
            len: self.len,
            edges: self.edges,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ContextSig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let parts = ContextParts::deserialize(deserializer)?;
        Self::checked(parts.len, parts.edges).map_err(serde::de::Error::custom)
    }
}

impl Serialize for AttachSig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.bits.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for AttachSig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let bits = u16::deserialize(deserializer)?;
        Self::checked(bits, MAX_SUFFIX_K).map_err(serde::de::Error::custom)
    }
}
