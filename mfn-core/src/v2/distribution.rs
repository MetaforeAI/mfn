//! Multi-node distribution, three-tier zoning, causal keys, and replication envelopes.
use super::{validate_pool_id, OperationId, MAX_VECTOR_DIMENSION};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{cmp::Ordering, collections::BTreeSet, fmt};
use uuid::{Uuid, Variant, Version};

pub const REPLICATION_FORMAT_VERSION: u32 = 1;
pub const DEFAULT_HOT_MAX_AGE_HOURS: u32 = 24;
pub const DEFAULT_HOT_MAX_MEMORIES: usize = 50_000;
pub const DEFAULT_WARM_MAX_AGE_HOURS: u32 = 72;
pub const DEFAULT_COLD_MAX_AGE_HOURS: u32 = 168;
pub const DEFAULT_MIN_COLD_REPLICAS: u8 = 1;

type DistResult = std::result::Result<(), DistributionError>;

/// Structured validation error preserving normative distribution and zoning error codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistributionError {
    pub code: &'static str,
    pub message: &'static str,
}

impl DistributionError {
    #[must_use]
    pub const fn invalid(message: &'static str) -> Self {
        Self {
            code: "invalid_request",
            message,
        }
    }

    #[must_use]
    pub const fn zone_policy(message: &'static str) -> Self {
        Self {
            code: "zone_policy_invalid",
            message,
        }
    }
}

impl fmt::Display for DistributionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for DistributionError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineMode {
    Logical,
    Contextual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplicationMode {
    LocalOpt,
    #[serde(rename = "full_5layer")]
    Full5Layer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DistributionMode {
    FullMirror,
    ScopedFederated,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColdRecallPolicy {
    Never,
    #[default]
    OnMiss,
    Always,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoolPeerRole {
    Replica,
    Federate,
    ColdArchive,
}

/// Three-tier storage zoning policy for one pool (`docs/contracts/v2-zoning.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolZoning {
    #[serde(default = "def_hot_age")]
    pub hot_max_age_hours: u32,
    #[serde(default = "def_hot_mem")]
    pub hot_max_memories: usize,
    #[serde(default = "def_warm_age")]
    pub warm_max_age_hours: u32,
    #[serde(default = "def_cold_age")]
    pub cold_max_age_hours: Option<u32>,
    #[serde(default = "def_min_cold")]
    pub min_cold_replicas: u8,
    #[serde(default)]
    pub cold_recall: ColdRecallPolicy,
    #[serde(default)]
    pub hot_scope_prefixes: Vec<String>,
    #[serde(default)]
    pub cold_peers: Vec<String>,
}

impl Default for PoolZoning {
    fn default() -> Self {
        Self {
            hot_max_age_hours: DEFAULT_HOT_MAX_AGE_HOURS,
            hot_max_memories: DEFAULT_HOT_MAX_MEMORIES,
            warm_max_age_hours: DEFAULT_WARM_MAX_AGE_HOURS,
            cold_max_age_hours: Some(DEFAULT_COLD_MAX_AGE_HOURS),
            min_cold_replicas: DEFAULT_MIN_COLD_REPLICAS,
            cold_recall: ColdRecallPolicy::OnMiss,
            hot_scope_prefixes: Vec::new(),
            cold_peers: Vec::new(),
        }
    }
}

impl PoolZoning {
    pub fn validate(&self) -> DistResult {
        let ok = (1..=8_760).contains(&self.hot_max_age_hours)
            && (1..=10_000_000).contains(&self.hot_max_memories)
            && (1..=87_600).contains(&self.warm_max_age_hours)
            && self.warm_max_age_hours >= self.hot_max_age_hours
            && self
                .cold_max_age_hours
                .is_none_or(|c| (1..=876_000).contains(&c) && c >= self.warm_max_age_hours)
            && (1..=8).contains(&self.min_cold_replicas);
        if !ok {
            return Err(DistributionError::zone_policy(
                "zoning thresholds out of bounds",
            ));
        }
        validate_prefixes(&self.hot_scope_prefixes, DistributionError::zone_policy)?;
        validate_cold_peers(&self.cold_peers)
    }

    pub fn validate_known_peers(&self, known: &BTreeSet<String>) -> DistResult {
        self.cold_peers
            .iter()
            .all(|id| known.contains(id))
            .then_some(())
            .ok_or_else(|| DistributionError::zone_policy("cold_peers contains unpinned node_id"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolEmbedPinEntry {
    pub space_id: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canary_sha256: Option<String>,
    pub dimensions: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
}

impl PoolEmbedPinEntry {
    pub fn validate(&self) -> DistResult {
        let ok = valid_text(&self.space_id, 128)
            && valid_text(&self.model, 256)
            && (1..=MAX_VECTOR_DIMENSION).contains(&self.dimensions)
            && (self.model_digest.is_some() || self.canary_sha256.is_some())
            && self.model_digest.as_deref().is_none_or(is_lower_hex_64)
            && self.canary_sha256.as_deref().is_none_or(is_lower_hex_64);
        if !ok {
            return Err(DistributionError::invalid("invalid embed_pin entry"));
        }
        validate_tier(self.tier.as_deref(), self.dimensions)
    }

    #[must_use]
    pub fn matches(&self, other: &Self) -> bool {
        (self.model_digest.is_some() || self.canary_sha256.is_some())
            && self.space_id == other.space_id
            && self.model == other.model
            && self.model_digest == other.model_digest
            && self.canary_sha256 == other.canary_sha256
            && self.dimensions == other.dimensions
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolEmbedPins {
    pub primary: PoolEmbedPinEntry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<PoolEmbedPinEntry>,
}

impl PoolEmbedPins {
    pub fn validate(&self) -> DistResult {
        self.primary.validate()?;
        self.context
            .as_ref()
            .map_or(Ok(()), PoolEmbedPinEntry::validate)
    }

    #[must_use]
    pub fn matches(&self, other: &Self) -> bool {
        let ctx_ok = match (&self.context, &other.context) {
            (None, None) => true,
            (Some(a), Some(b)) => a.matches(b),
            _ => false,
        };
        self.primary.matches(&other.primary) && ctx_ok
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolPeerBinding {
    pub node_id: String,
    pub role: PoolPeerRole,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope_prefixes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolDistribution {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_mode: Option<EngineMode>,
    pub replication_mode: ReplicationMode,
    pub distribution_mode: DistributionMode,
    pub embed_pin: PoolEmbedPins,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<PoolPeerBinding>,
    #[serde(default)]
    pub zoning: PoolZoning,
}

impl PoolDistribution {
    #[must_use]
    pub fn resolved_engine_mode(&self) -> EngineMode {
        self.engine_mode
            .unwrap_or(if self.embed_pin.context.is_some() {
                EngineMode::Contextual
            } else {
                EngineMode::Logical
            })
    }

    pub fn validate(&self) -> DistResult {
        if self.engine_mode == Some(EngineMode::Logical) && self.embed_pin.context.is_some() {
            return Err(DistributionError::invalid(
                "logical mode forbids context embed_pin",
            ));
        }
        self.embed_pin.validate()?;
        validate_prefixes(&self.scope_prefixes, DistributionError::invalid)?;
        validate_pool_peers(&self.peers)?;
        self.zoning.validate()
    }
}

/// Deterministic total-order causal key `(occurred_at_us, origin_node_id)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CausalKey {
    pub occurred_at_us: u64,
    pub origin_node_id: String,
}

impl Ord for CausalKey {
    fn cmp(&self, other: &Self) -> Ordering {
        self.occurred_at_us
            .cmp(&other.occurred_at_us)
            .then_with(|| {
                self.origin_node_id
                    .as_bytes()
                    .cmp(other.origin_node_id.as_bytes())
            })
    }
}

impl PartialOrd for CausalKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Monotonic tombstone rule: tombstone ALWAYS wins unless superseded by strictly higher `put > tombstone`.
#[must_use]
pub fn tombstone_wins(tombstone: &CausalKey, put: &CausalKey) -> bool {
    put <= tombstone
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplicationKind {
    Put,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplicationEnvelope {
    pub format_version: u32,
    pub origin_node_id: String,
    pub origin_seq: u64,
    pub operation_id: OperationId,
    pub intent_hash: String,
    pub pool_id: String,
    pub pool_incarnation: Uuid,
    pub hop_count: u8,
    pub occurred_at_us: u64,
    pub kind: ReplicationKind,
    pub embed_pin: PoolEmbedPins,
    pub payload: Value,
}

impl ReplicationEnvelope {
    #[must_use]
    pub fn causal_key(&self) -> CausalKey {
        CausalKey {
            occurred_at_us: self.occurred_at_us,
            origin_node_id: self.origin_node_id.clone(),
        }
    }

    pub fn validate(&self) -> DistResult {
        let ok = self.format_version == REPLICATION_FORMAT_VERSION
            && is_valid_node_id(&self.origin_node_id)
            && self.origin_seq >= 1
            && self.occurred_at_us >= 1
            && is_lower_hex_64(&self.intent_hash)
            && validate_pool_id(&self.pool_id).is_ok()
            && is_uuidv4(self.pool_incarnation)
            && self.payload.is_object();
        if !ok {
            return Err(DistributionError::invalid("invalid replication envelope"));
        }
        self.embed_pin.validate()
    }
}

/// Validate a canonical `<slug>-<lowercase-uuidv4>` node identity (`<= 128` ASCII bytes).
#[must_use]
pub fn is_valid_node_id(value: &str) -> bool {
    let b = value.as_bytes();
    if !value.is_ascii() || !(38..=128).contains(&b.len()) || b[b.len() - 37] != b'-' {
        return false;
    }
    let (slug, suffix) = (&b[..b.len() - 37], &value[b.len() - 36..]);
    let ok = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    !slug.is_empty()
        && slug.len() <= 32
        && ok(slug[0])
        && ok(slug[slug.len() - 1])
        && slug.iter().all(|&c| ok(c) || c == b'-')
        && Uuid::parse_str(suffix)
            .is_ok_and(|id| is_uuidv4(id) && id.hyphenated().to_string() == suffix)
}

fn is_uuidv4(id: Uuid) -> bool {
    id.get_version() == Some(Version::Random) && id.get_variant() == Variant::RFC4122
}
fn is_lower_hex_64(v: &str) -> bool {
    v.len() == 64 && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
fn valid_text(v: &str, max: usize) -> bool {
    !v.is_empty() && v.len() <= max && !v.chars().any(char::is_control)
}
fn validate_tier(tier: Option<&str>, dims: usize) -> DistResult {
    let ok = matches!(
        (tier, dims),
        (None, _)
            | (Some("awareness"), 768)
            | (Some("precision"), 1024..=2560)
            | (Some("high_fidelity"), 3072..=8192)
    );
    ok.then_some(())
        .ok_or_else(|| DistributionError::invalid("embed_pin tier/dimensions mismatch"))
}

fn validate_prefixes(
    prefixes: &[String],
    err: fn(&'static str) -> DistributionError,
) -> DistResult {
    let mut seen = BTreeSet::new();
    let ok = prefixes.len() <= 64
        && prefixes
            .iter()
            .all(|p| valid_text(p, 128) && seen.insert(p.as_str()));
    ok.then_some(())
        .ok_or_else(|| err("invalid or duplicate scope_prefixes"))
}

fn validate_cold_peers(peers: &[String]) -> DistResult {
    let mut seen = BTreeSet::new();
    let ok = peers.len() <= 8
        && peers
            .iter()
            .all(|id| is_valid_node_id(id) && seen.insert(id.as_str()));
    ok.then_some(())
        .ok_or_else(|| DistributionError::zone_policy("invalid cold_peers"))
}

fn validate_pool_peers(peers: &[PoolPeerBinding]) -> DistResult {
    if peers.len() > 32 {
        return Err(DistributionError::invalid("peers exceeds 32 bindings"));
    }
    let mut seen = BTreeSet::new();
    for peer in peers {
        if !is_valid_node_id(&peer.node_id) || !seen.insert((peer.node_id.as_str(), peer.role)) {
            return Err(DistributionError::invalid("invalid or duplicate pool peer"));
        }
        validate_prefixes(&peer.scope_prefixes, DistributionError::invalid)?;
    }
    Ok(())
}

fn def_hot_age() -> u32 {
    DEFAULT_HOT_MAX_AGE_HOURS
}
fn def_hot_mem() -> usize {
    DEFAULT_HOT_MAX_MEMORIES
}
fn def_warm_age() -> u32 {
    DEFAULT_WARM_MAX_AGE_HOURS
}
fn def_cold_age() -> Option<u32> {
    Some(DEFAULT_COLD_MAX_AGE_HOURS)
}
fn def_min_cold() -> u8 {
    DEFAULT_MIN_COLD_REPLICAS
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DIG_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const DIG_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const NODE_A: &str = "node-a-550e8400-e29b-41d4-a716-446655440000";
    const NODE_B: &str = "node-b-6ba7b810-9dad-41d1-80b4-00c04fd430c8";

    #[test]
    fn zoning_distribution_and_causal_rules() {
        let z: PoolZoning = serde_json::from_value(json!({})).unwrap();
        assert_eq!(z, PoolZoning::default());
        assert_eq!((z.hot_max_age_hours, z.hot_max_memories), (24, 50_000));
        assert_eq!(
            (z.warm_max_age_hours, z.cold_max_age_hours),
            (72, Some(168))
        );
        assert_eq!(
            (z.min_cold_replicas, z.cold_recall),
            (1, ColdRecallPolicy::OnMiss)
        );
        assert!(z.validate().is_ok());
        let inf: PoolZoning = serde_json::from_value(json!({"cold_max_age_hours": null})).unwrap();
        assert!(inf.cold_max_age_hours.is_none() && inf.validate().is_ok());
        let bad = PoolZoning {
            warm_max_age_hours: 12,
            ..PoolZoning::default()
        };
        assert_eq!(bad.validate().unwrap_err().code, "zone_policy_invalid");
        let raw = json!({"replication_mode": "full_5layer", "distribution_mode": "scoped_federated",
        "embed_pin": {
            "primary": {"space_id": "p", "model": "m", "model_digest": DIG_A, "dimensions": 768, "tier": "awareness"},
            "context": {"space_id": "c", "model": "q", "model_digest": DIG_B, "dimensions": 2560, "tier": "precision"}
        }});
        let mut d: PoolDistribution = serde_json::from_value(raw).unwrap();
        assert_eq!(
            (d.replication_mode, d.resolved_engine_mode()),
            (ReplicationMode::Full5Layer, EngineMode::Contextual)
        );
        assert!(d.validate().is_ok());
        d.engine_mode = Some(EngineMode::Logical);
        assert_eq!(d.validate().unwrap_err().code, "invalid_request");
        let k = |t, n: &str| CausalKey {
            occurred_at_us: t,
            origin_node_id: n.into(),
        };
        let (a, b, c) = (k(100, NODE_A), k(100, NODE_B), k(101, NODE_A));
        assert!(a < b && b < c && tombstone_wins(&a, &a) && tombstone_wins(&b, &a));
        assert!(!tombstone_wins(&a, &b) && !tombstone_wins(&b, &c));
    }
}
