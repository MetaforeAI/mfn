//! Occurrence-prefix-conditioned successors. The longest adequately supported
//! similarity- or identity-matched prefix (up to four memories) refines pool
//! evidence; absent support or eligible continuations, back off to shorter prefixes
//! or pool transitions. A session label alone never outranks stronger evidence.
//! Reads never mutate and take their clock only from the payload.
use super::{
    activation_score::Scoring,
    context,
    experience::{session_key, validate_session},
    reads::check_clock,
    CpeStore, Result, StoreError,
};
use mfn_core::v2::{payload::TurnSession, ContractError, MemoryId};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Instant};

pub(super) const OPERATION: &str = "internal.context.activate";
const MAX_ACTIVE: usize = 64;
const MAX_TOP_K: usize = 64;
pub(super) const MAX_CONTEXT_POSITIONS: usize = 3;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextActivate {
    pub session: TurnSession,
    pub active: Vec<Active>,
    #[serde(default)]
    pub context: Vec<Vec<ActiveCue>>,
    pub now_us: u64,
    pub top_k: usize,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Active {
    pub memory_id: MemoryId,
    pub weight: f64,
}

/// Similarity-weighted predecessor cue for a context position (newest first).
pub type ActiveCue = Active;

/// `via` is the active memory this one follows that contributed most to its score.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Successor {
    pub memory_id: MemoryId,
    pub score: f64,
    pub via: MemoryId,
    pub evidence_count: u64,
    pub due: bool,
    pub prefix: usize,
    pub support_total: f64,
    pub timing: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Activation {
    pub successors: Vec<Successor>,
    pub transitions_examined: usize,
    pub backoff: Option<String>,
}

pub(super) struct ValidatedQuery {
    pub active: BTreeMap<MemoryId, f64>,
    pub context: Vec<BTreeMap<MemoryId, f64>>,
}

fn invalid<T>(reason: &'static str) -> Result<T> {
    Err(StoreError::Contract(ContractError::Config(reason)))
}

fn validate_weights(
    entries: &[Active],
    limit: usize,
    size_error: &'static str,
    duplicate_error: &'static str,
) -> Result<BTreeMap<MemoryId, f64>> {
    if entries.len() > limit {
        return invalid(size_error);
    }
    let mut weights = BTreeMap::new();
    for member in entries {
        if !(member.weight.is_finite() && member.weight > 0.0 && member.weight <= 1.0) {
            return invalid("activation weight is in (0, 1]");
        }
        if weights.insert(member.memory_id, member.weight).is_some() {
            return invalid(duplicate_error);
        }
    }
    Ok(weights)
}

impl ContextActivate {
    /// Active set by memory ID: 1..=64 distinct members, plus 0..=3 context
    /// positions of 0..=64 distinct members, each with finite weight in (0, 1].
    pub fn validate(&self) -> Result<BTreeMap<MemoryId, f64>> {
        self.validate_query().map(|validated| validated.active)
    }

    pub(super) fn validate_query(&self) -> Result<ValidatedQuery> {
        validate_session(&self.session)?;
        if self.active.is_empty() {
            return invalid("activate takes 1..=64 active memories");
        }
        if !(1..=MAX_TOP_K).contains(&self.top_k) {
            return invalid("activate top_k is 1..=64");
        }
        if self.context.len() > MAX_CONTEXT_POSITIONS {
            return invalid("activate context takes 0..=3 positions");
        }
        let active = validate_weights(
            &self.active,
            MAX_ACTIVE,
            "activate takes 1..=64 active memories",
            "duplicate active memory",
        )?;
        let context = self
            .context
            .iter()
            .map(|position| {
                validate_weights(
                    position,
                    MAX_ACTIVE,
                    "activate context position takes 0..=64 memories",
                    "duplicate context memory",
                )
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(ValidatedQuery { active, context })
    }
}

impl CpeStore {
    pub fn activate(
        &self,
        name: &str,
        query: &ContextActivate,
        deadline: Instant,
    ) -> Result<Activation> {
        mfn_core::v2::validate_pool_id(name)?;
        let validated = query.validate_query()?;
        let state = self.read_until(deadline)?;
        let pool = state.pools.get(name).ok_or(StoreError::PoolNotFound)?;
        let graph = &pool.graph;
        let session = session_key(&query.session);
        let session_context = context::of(graph, &session, &validated.active);
        let scoring = Scoring {
            graph,
            session: &session,
            weights: &validated.active,
            query_context: &validated.context,
            session_context: &session_context,
            now_us: query.now_us,
            deadline,
        };
        let result = scoring.score(query.top_k)?;
        check_clock(0, deadline)?;
        Ok(result)
    }
}
