//! Journal effects, Format 5 (pure structural shapes).
//! An observation journals `node_count`, normalized `edges`, `extends`, and the
//! compact base64 eviction chosen at admission. Formats 1..=4 are refused as
//! legacy and left untouched on disk.
use super::{
    shape::{check_extends, ContextSig, Edge, Graph, ShapeKey, OBSERVE_EDGES, OBSERVE_NODES},
    Result, StoreError,
};
use mfn_core::v2::payload::PoolDescriptor;
use serde::{Deserialize, Serialize};

pub(super) const FORMAT: u64 = 5;
/// 1: pattern registry. 2: shapes without extends. 3: JSON eviction lists.
/// 4: layer-2 coded shapes.
const LEGACY_FORMATS: [u64; 4] = [1, 2, 3, 4];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Effect {
    PoolPut {
        pool_id: String,
        descriptor: PoolDescriptor,
        budget_bytes: usize,
    },
    PoolDelete {
        pool_id: String,
    },
    ShapeObserve {
        pool_id: String,
        occurred_at_us: u64,
        node_count: u16,
        edges: Vec<Edge>,
        extends: u16,
        #[serde(with = "super::evicted::victims")]
        evicted: Vec<ShapeKey>,
        #[serde(with = "super::evicted::contexts")]
        dropped: Vec<ContextSig>,
    },
}

impl Effect {
    pub fn encode(&self) -> Result<serde_json::Value> {
        let mut value = serde_json::to_value(self)?;
        value["format_version"] = serde_json::json!(FORMAT);
        Ok(value)
    }

    pub fn decode(value: &serde_json::Value) -> Result<Self> {
        let mut canonical = format(value)?.clone();
        canonical
            .as_object_mut()
            .ok_or(StoreError::InvalidRecord)?
            .remove("format_version");
        let effect: Self = serde_json::from_value(canonical)?;
        if let Self::ShapeObserve { .. } = &effect {
            effect.graph()?;
        }
        Ok(effect)
    }

    /// Validates and constructs the observed Format-5 graph.
    pub fn graph(&self) -> Result<Graph> {
        let Self::ShapeObserve {
            node_count,
            edges,
            extends,
            ..
        } = self
        else {
            return Err(StoreError::InvalidRecord);
        };
        if !OBSERVE_NODES.contains(node_count) {
            return Err(StoreError::InvalidRecord);
        }
        check_extends(*extends, *node_count)?;
        Ok(Graph::new(*node_count, edges, OBSERVE_EDGES)?)
    }
}

/// Returns `value` when it carries Format 5; `Legacy` for formats 1..=4.
pub(super) fn format(value: &serde_json::Value) -> Result<&serde_json::Value> {
    match value["format_version"].as_u64() {
        Some(FORMAT) => Ok(value),
        Some(old) if LEGACY_FORMATS.contains(&old) => Err(StoreError::Legacy),
        _ => Err(StoreError::InvalidRecord),
    }
}
