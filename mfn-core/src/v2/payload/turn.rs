//! `turn.recall` request (coordinator-only composite read; docs/contracts/v2-turn.md).
use super::{
    turn_deep::RecallDeep,
    turn_ingest::{SubjectKind, MAX_SUBJECTS},
    validate::{collection, identifier, tags},
};
use crate::v2::{ContractError, MemoryId, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// UTF-8 byte bounds and collection limits of the frozen request shape.
pub const MAX_QUERY_BYTES: usize = 8192;
pub const MAX_CONTEXT_BYTES: usize = 2048;
pub const MAX_SCOPE_ALTERNATIVES: usize = 16;
pub const MAX_SCOPE_TAGS: usize = 4;
pub const MAX_WINDOW_IDS: usize = 64;
pub const MAX_EXCLUDED_IDS: usize = 256;
pub const MAX_WEIGHT_TAGS: usize = 8;
/// Largest per-layer recall section limit (and `max_per_session` cap).
pub const MAX_SECTION: usize = 32;
/// The largest explicit union limit: five layers of at most 32 memories each.
pub const MAX_UNION_LIMIT: usize = 160;
/// Bounds and defaults for optional additive `turn.recall` standing tail recall.
pub const MAX_STANDING_TAGS: usize = 8;
pub const MAX_STANDING_LIMIT: usize = 8;
pub const DEFAULT_STANDING_LIMIT: usize = 3;
pub const DEFAULT_STANDING_MIN_SEMANTIC: f64 = 0.35;

/// Whether Layer 3 may seed from query subject hubs when no memory fired on Layers 1 or 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectSeeding {
    /// Seed subject hubs only alongside at least one L1/L2 memory seed (default).
    Grounded,
    /// Allow subject hubs to seed Layer 3 even when no memory fired on Layers 1 or 2.
    Direct,
}

/// Edge-decay mode forwarded to Layer 3 during `turn.recall`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecallDecay {
    /// Use Layer 3's default time-decay curve.
    Default,
    /// Evaluate Layer 3 edges without time decay (`"flat"`).
    Flat,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuerySubject {
    pub kind: SubjectKind,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnQuery {
    pub text: String,
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<QuerySubject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject_seeding: Option<SubjectSeeding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Chat,
    Room,
    Scene,
    Feed,
}

impl SessionKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Room => "room",
            Self::Scene => "scene",
            Self::Feed => "feed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnSession {
    pub kind: SessionKind,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnActor {
    pub key: String,
}

/// Alternatives are ANDed within and ORed across; empty means no MFN filter.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallScope {
    #[serde(default)]
    pub any: Vec<Vec<String>>,
}

/// The memories the caller already holds in its context: they cue the recall and never come
/// back in it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallWindow {
    /// Newest first.
    #[serde(default)]
    pub memory_ids: Vec<MemoryId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallLimits {
    /// An explicit limit of the one answer's memories (1..=160); absent, the answer holds every
    /// layer's memories, deduplicated, and nothing is cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<usize>,
    /// At most this many memories in each layer's own recall (`recalls.layer1` ..
    /// `recalls.layer5`). Layer 1's is always made (1..=32); 0 for layers 2 to 5 means that
    /// layer's own recall is not made: no section, no evidence from it.
    #[serde(default = "default_section")]
    pub layer1: usize,
    #[serde(default = "default_section")]
    pub layer2: usize,
    #[serde(default = "default_section")]
    pub layer3: usize,
    #[serde(default = "default_section")]
    pub layer4: usize,
    #[serde(default = "default_section")]
    pub layer5: usize,
    /// Optional override of the embedder's default semantic floor (-1.0..=1.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_semantic: Option<f64>,
    /// Optional soft per-session cap per layer (1..=32); deferred hits backfill when sparse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_per_session: Option<usize>,
}

impl Default for RecallLimits {
    fn default() -> Self {
        Self {
            top_k: None,
            layer1: default_section(),
            layer2: default_section(),
            layer3: default_section(),
            layer4: default_section(),
            layer5: default_section(),
            min_semantic: None,
            max_per_session: None,
        }
    }
}

/// Per-tag recall weights: a memory weighs the smallest factor among its tags in the map,
/// 1 when none is; weight 0 removes it from the results.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallWeights {
    #[serde(default)]
    pub tags: BTreeMap<String, f64>,
}

/// Optional additive standing-memory tail recall reusing the primary query vector.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallStanding {
    pub tags: Vec<String>,
    #[serde(default = "default_standing_limit")]
    pub limit: usize,
    #[serde(default = "default_standing_min_semantic")]
    pub min_semantic: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnRecall {
    pub query: TurnQuery,
    pub session: TurnSession,
    #[serde(default)]
    pub actor: Option<TurnActor>,
    #[serde(default)]
    pub scope: RecallScope,
    #[serde(default)]
    pub window: RecallWindow,
    #[serde(default)]
    pub exclude_memory_ids: Vec<MemoryId>,
    #[serde(default)]
    pub limits: RecallLimits,
    #[serde(default)]
    pub weights: RecallWeights,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decay: Option<RecallDecay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<RecallStanding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep: Option<RecallDeep>,
}

impl TurnQuery {
    fn validate(&self) -> Result<()> {
        let text = self.text.len();
        if text == 0 || text > MAX_QUERY_BYTES {
            return Err(ContractError::Config("query.text is 1..8192 UTF-8 bytes"));
        }
        if self
            .context
            .as_ref()
            .is_some_and(|value| value.len() > MAX_CONTEXT_BYTES)
        {
            return Err(ContractError::Config(
                "query.context is at most 2048 UTF-8 bytes",
            ));
        }
        collection(self.subjects.len(), MAX_SUBJECTS)?;
        for subject in &self.subjects {
            identifier(&subject.key)?;
        }
        Ok(())
    }
}

impl TurnRecall {
    /// Every byte, count and range rule of the request schema.
    ///
    /// # Errors
    /// The first violated rule.
    pub fn validate(&self) -> Result<()> {
        self.query.validate()?;
        identifier(&self.session.id)?;
        if let Some(actor) = &self.actor {
            identifier(&actor.key)?;
        }
        if self.as_of_us == Some(0) {
            return Err(ContractError::Config("as_of_us must be positive"));
        }
        if matches!((self.since_us, self.until_us), (Some(since), Some(until)) if since > until) {
            return Err(ContractError::Config("since_us must not exceed until_us"));
        }
        collection(self.scope.any.len(), MAX_SCOPE_ALTERNATIVES)?;
        for alternative in &self.scope.any {
            if alternative.is_empty() || alternative.len() > MAX_SCOPE_TAGS {
                return Err(ContractError::Config("1..4 tags per scope alternative"));
            }
            tags(alternative)?;
        }
        collection(self.window.memory_ids.len(), MAX_WINDOW_IDS)?;
        collection(self.exclude_memory_ids.len(), MAX_EXCLUDED_IDS)?;
        if let Some(standing) = &self.standing {
            standing.validate()?;
        }
        if let Some(deep) = &self.deep {
            deep.validate()?;
        }
        self.limits.validate()?;
        self.weights.validate()
    }
}

impl RecallLimits {
    fn validate(&self) -> Result<()> {
        let within = self
            .top_k
            .is_none_or(|limit| (1..=MAX_UNION_LIMIT).contains(&limit))
            && (1..=MAX_SECTION).contains(&self.layer1)
            && self.sections().iter().all(|limit| *limit <= MAX_SECTION)
            && self
                .min_semantic
                .is_none_or(|floor| floor.is_finite() && floor.abs() <= 1.0)
            && self
                .max_per_session
                .is_none_or(|cap| (1..=MAX_SECTION).contains(&cap));
        if !within {
            return Err(ContractError::Config("recall limits out of range"));
        }
        Ok(())
    }
}

impl RecallLimits {
    /// The section limit of `layer` (1..=5); 0 for any other layer.
    #[must_use]
    pub fn section(&self, layer: u8) -> usize {
        match layer {
            1 => self.layer1,
            2..=5 => self.sections()[usize::from(layer - 2)],
            _ => 0,
        }
    }

    /// Whether this recall makes `layer`'s own recall: layer 1's always; layers 2 to 5
    /// unless their limit is 0. A layer's own recall not made never stops another layer's
    /// recall from reading what it holds.
    #[must_use]
    pub fn asks(&self, layer: u8) -> bool {
        self.section(layer) != 0
    }

    fn sections(&self) -> [usize; 4] {
        [self.layer2, self.layer3, self.layer4, self.layer5]
    }
}

impl RecallWeights {
    /// 0..8 tags, each 1..128 bytes without control characters, factors in [0, 1].
    fn validate(&self) -> Result<()> {
        collection(self.tags.len(), MAX_WEIGHT_TAGS)?;
        for (tag, factor) in &self.tags {
            identifier(tag)?;
            if !factor.is_finite() || !(0.0..=1.0).contains(factor) {
                return Err(ContractError::Config("weights.tags factors are in [0, 1]"));
            }
        }
        Ok(())
    }
}

impl RecallStanding {
    fn validate(&self) -> Result<()> {
        if self.tags.is_empty() || self.tags.len() > MAX_STANDING_TAGS {
            return Err(ContractError::Config("standing.tags requires 1..=8 tags"));
        }
        for tag in &self.tags {
            identifier(tag)?;
        }
        let ok = self.limit <= MAX_STANDING_LIMIT
            && self.min_semantic.is_finite()
            && self.min_semantic.abs() <= 1.0;
        if !ok {
            return Err(ContractError::Config("standing parameters out of range"));
        }
        Ok(())
    }
}

fn default_section() -> usize {
    8
}

fn default_standing_limit() -> usize {
    DEFAULT_STANDING_LIMIT
}

fn default_standing_min_semantic() -> f64 {
    DEFAULT_STANDING_MIN_SEMANTIC
}

#[cfg(test)]
mod tests {
    use super::TurnRecall;
    use serde_json::json;

    #[test]
    fn as_of_us_accepts_positive_and_absent_and_rejects_zero() {
        let req = |v| serde_json::from_value::<TurnRecall>(v).unwrap();
        let base = json!({"query": {"text": "hello"}, "session": {"kind": "chat", "id": "s1"}});
        let absent = req(base);
        assert_eq!(absent.as_of_us, None);
        absent.validate().unwrap();
        let positive = req(
            json!({"query": {"text": "hello"}, "session": {"kind": "chat", "id": "s1"}, "as_of_us": 1_794_052_800_000_000_u64}),
        );
        assert_eq!(positive.as_of_us, Some(1_794_052_800_000_000));
        positive.validate().unwrap();
        let zero = req(
            json!({"query": {"text": "hello"}, "session": {"kind": "chat", "id": "s1"}, "as_of_us": 0}),
        );
        assert!(zero.validate().is_err());
    }

    #[test]
    fn query_subjects_validates_bounds_keys_and_denies_unknown_fields() {
        let twelve: Vec<_> = (0..12)
            .map(|i| json!({"kind": "entity", "key": format!("item-{i}")}))
            .collect();
        let valid: TurnRecall = serde_json::from_value(json!({
            "query": {"text": "hello", "subjects": twelve},
            "session": {"kind": "chat", "id": "s1"},
        }))
        .unwrap();
        valid.validate().unwrap();

        let thirteen: Vec<_> = (0..13)
            .map(|i| json!({"kind": "entity", "key": format!("item-{i}")}))
            .collect();
        let too_many: TurnRecall = serde_json::from_value(json!({
            "query": {"text": "hello", "subjects": thirteen},
            "session": {"kind": "chat", "id": "s1"},
        }))
        .unwrap();
        assert!(too_many.validate().is_err());

        let bad_key: TurnRecall = serde_json::from_value(json!({
            "query": {"text": "hello", "subjects": [{"kind": "actor", "key": ""}]},
            "session": {"kind": "chat", "id": "s1"},
        }))
        .unwrap();
        assert!(bad_key.validate().is_err());

        let extra_label = json!({
            "query": {"text": "hello", "subjects": [{"kind": "entity", "key": "k", "label": "k"}]},
            "session": {"kind": "chat", "id": "s1"},
        });
        assert!(serde_json::from_value::<TurnRecall>(extra_label).is_err());
    }

    #[test]
    fn gap_fix_fields_parse_serialize_and_validate() {
        use super::{RecallDecay, SubjectSeeding};
        let minimal: TurnRecall = serde_json::from_value(json!({
            "query": {"text": "q"},
            "session": {"kind": "chat", "id": "s1"},
        }))
        .unwrap();
        let wire = serde_json::to_value(&minimal).unwrap();
        for key in ["since_us", "until_us", "decay", "standing", "deep"] {
            assert!(wire.get(key).is_none(), "{key} must be omitted when None");
        }
        assert!(wire["query"].get("subject_seeding").is_none());
        assert!(wire["limits"].get("max_per_session").is_none());

        let full: TurnRecall = serde_json::from_value(json!({
            "query": {"text": "q", "subject_seeding": "direct"},
            "session": {"kind": "chat", "id": "s1"},
            "since_us": 100,
            "until_us": 100,
            "decay": "flat",
            "limits": {"max_per_session": 32},
        }))
        .unwrap();
        assert_eq!(full.query.subject_seeding, Some(SubjectSeeding::Direct));
        assert_eq!(full.decay, Some(RecallDecay::Flat));
        full.validate().unwrap();

        let inverted: TurnRecall = serde_json::from_value(json!({
            "query": {"text": "q", "subject_seeding": "grounded"},
            "session": {"kind": "chat", "id": "s1"},
            "since_us": 200,
            "until_us": 100,
            "decay": "default",
        }))
        .unwrap();
        assert!(inverted.validate().is_err());

        for bad in [0usize, 33] {
            let req: TurnRecall = serde_json::from_value(json!({
                "query": {"text": "q"},
                "session": {"kind": "chat", "id": "s1"},
                "limits": {"max_per_session": bad},
            }))
            .unwrap();
            assert!(req.validate().is_err(), "max_per_session={bad} must fail");
        }
    }

    #[test]
    fn standing_defaults_and_validation() {
        let p = |s| -> serde_json::Result<TurnRecall> {
            let v = json!({"query":{"text":"q"},"session":{"kind":"chat","id":"s1"},"standing":s});
            serde_json::from_value(v)
        };
        let mut r = p(json!({"tags": ["rule"]})).unwrap();
        let s = r.standing.as_ref().unwrap();
        assert!(s.limit == 3 && (s.min_semantic - 0.35).abs() < f64::EPSILON);
        let mk = |n| (0..n).map(|i| format!("t{i}")).collect::<Vec<_>>();
        let ok = |v| p(v).unwrap().validate().is_ok();
        assert!(ok(json!({"tags": mk(8), "limit": 0, "min_semantic": -1.0})));
        assert!(ok(json!({"tags": ["a"], "limit": 8, "min_semantic": 1.0})));
        assert!(!ok(json!({"tags": []})) && !ok(json!({"tags": mk(9)})));
        assert!(!ok(json!({"tags": [""]})) && !ok(json!({"tags": ["a\nb"]})));
        assert!(!ok(json!({"tags": ["x".repeat(129)]})) && !ok(json!({"tags": ["a"], "limit": 9})));
        assert!(!ok(json!({"tags": ["a"], "min_semantic": 1.01})));
        assert!(!ok(json!({"tags": ["a"], "min_semantic": -1.01})));
        r.standing.as_mut().unwrap().min_semantic = f64::NAN;
        assert!(r.validate().is_err());
        r.standing.as_mut().unwrap().min_semantic = f64::INFINITY;
        assert!(r.validate().is_err());
        assert!(p(json!({})).is_err() && p(json!({"tags": ["a"], "x": 1})).is_err());
    }
}
