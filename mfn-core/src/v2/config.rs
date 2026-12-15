use super::{ContractError, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, net::IpAddr, path::PathBuf, time::Duration};

const KEYS: &[&str] = &[
    "MFN_DATA_DIR",
    "MFN_RUNTIME_DIR",
    "MFN_API_BIND",
    "MFN_API_PORT",
    "MFN_AUTH_TOKEN_FILE",
    "MFN_CORS_ORIGINS",
    "MFN_CONTAINER_NETWORK",
    CONTROL_CHECKPOINT_DEADLINE_KEY,
    "MFN_EMBEDDERS_FILE",
    DSR_MAPPING_KEY,
    DSR_MAPPING_MISMATCH_KEY,
    "MFN_TOPOLOGY_MODE",
    "MFN_TLS_CERT_FILE",
    "MFN_TLS_KEY_FILE",
    "MFN_TLS_CA_FILE",
    "MFN_TLS_CRL_FILE",
    "MFN_PEERS_FILE",
    "MFN_PEER_MAX_INFLIGHT",
    "MFN_ALLOW_REMOTE_EMBEDDERS",
];

/// Multi-node gateway topology mode (`MFN_TOPOLOGY_MODE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopologyMode {
    #[default]
    Standalone,
    Hub,
    Spoke,
    Peer,
}

/// Default concurrent in-flight `/v2/peer/*` requests (`MFN_PEER_MAX_INFLIGHT`).
pub const DEFAULT_PEER_MAX_INFLIGHT: usize = 8;
const PEER_MAX_INFLIGHT_RANGE: std::ops::RangeInclusive<usize> = 1..=32;

/// Which learned mapping layer 2 keeps per caller vector pool.
pub const DSR_MAPPING_KEY: &str = "MFN_DSR_MAPPING";

/// The variant of the learned mapping (default: grown) that layer 2
/// keeps for each caller vector pool. Read by layer 2 only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DsrMapping {
    #[default]
    Grown,
    Sparse,
    /// Experimental capacity-matched linear association head.
    Linear,
    /// Experimental nonlinear association head.
    Mlp,
}

/// What layer 2 does at startup with a stored mapping it cannot use.
pub const DSR_MAPPING_MISMATCH_KEY: &str = "MFN_DSR_MAPPING_MISMATCH";

/// `refuse` (default): a stored mapping of another variant, configuration or seed, or
/// one whose rows do not restore, stops layer 2 from opening; `discard`: that pool's
/// learned state is discarded durably (a journalled record; records untouched) and it
/// starts unlearned. Read by layer 2 only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DsrMappingMismatch {
    #[default]
    Refuse,
    Discard,
}

/// Seconds one scheduled control checkpoint may run once it owns the engine-wide
/// checkpoint lock. The default matches the DSR, CPE, PSR and IFR scheduled
/// checkpoint bound; a slower checkpoint is deferred, never a readiness failure.
pub const CONTROL_CHECKPOINT_DEADLINE_KEY: &str = "MFN_CONTROL_CHECKPOINT_DEADLINE_SECONDS";
/// Default when the key is absent.
pub const DEFAULT_CONTROL_CHECKPOINT_DEADLINE: Duration = Duration::from_secs(300);
const CONTROL_CHECKPOINT_DEADLINE_SECONDS: std::ops::RangeInclusive<u64> = 1..=3600;

/// Environment-only operational contract. Directory/secret permissions are
/// checked by the runtime before startup, not by this pure configuration parser.
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    pub data_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub api_bind: IpAddr,
    pub api_port: u16,
    pub auth_token_file: PathBuf,
    pub cors_origins: Vec<String>,
    pub control_checkpoint_deadline: Duration,
    /// Optional private embedder pin file; read by the gateway only.
    pub embedders_file: Option<PathBuf>,
    /// Layer 2's learned mapping; read by layer 2 (and checked by the gateway).
    pub dsr_mapping: DsrMapping,
    /// What layer 2 does with a stored mapping it cannot use; read by layer 2 only.
    pub dsr_mapping_mismatch: DsrMappingMismatch,
    /// Gateway multi-node topology mode; read by the gateway only.
    pub topology_mode: TopologyMode,
    /// Optional TLS leaf + chain PEM file; read by the gateway only.
    pub tls_cert_file: Option<PathBuf>,
    /// Optional TLS PKCS#8 private key PEM file; read by the gateway only.
    pub tls_key_file: Option<PathBuf>,
    /// Optional trusted CA bundle PEM file; read by the gateway only.
    pub tls_ca_file: Option<PathBuf>,
    /// Optional CA-signed PEM CRL file; read by the gateway only.
    pub tls_crl_file: Option<PathBuf>,
    /// Optional pinned peer and ACL JSON file; read by the gateway only.
    pub peers_file: Option<PathBuf>,
    /// Dedicated `/v2/peer/*` concurrency bound; read by the gateway only.
    pub peer_max_inflight: usize,
    /// Explicit opt-in for `remote_https` embedders; read by the gateway only.
    pub allow_remote_embedders: bool,
}

impl RuntimeConfig {
    pub fn from_env() -> Result<Self> {
        let mut values = BTreeMap::new();
        for (key, value) in std::env::vars_os() {
            if !key.to_string_lossy().starts_with("MFN_") {
                continue;
            }
            let key = key
                .into_string()
                .map_err(|_| ContractError::Config("non-UTF8 MFN key"))?;
            let value = value
                .into_string()
                .map_err(|_| ContractError::Config("non-UTF8 MFN value"))?;
            values.insert(key, value);
        }
        Self::parse(&values)
    }
}

impl RuntimeConfig {
    pub fn parse(values: &BTreeMap<String, String>) -> Result<Self> {
        if values
            .keys()
            .any(|key| key.starts_with("MFN_") && !KEYS.contains(&key.as_str()))
        {
            return Err(ContractError::Config(
                "unsupported MFN environment variable",
            ));
        }
        let api_bind = values
            .get("MFN_API_BIND")
            .map_or("127.0.0.1", String::as_str)
            .parse::<IpAddr>()
            .map_err(|_| ContractError::Config("MFN_API_BIND"))?;
        let gateway = parse_gateway_options(values)?;
        let has_tls = gateway.tls_cert_file.is_some() && gateway.tls_key_file.is_some();
        validate_bind(api_bind, values.get("MFN_CONTAINER_NETWORK"), has_tls)?;
        Ok(Self {
            data_dir: absolute(values, "MFN_DATA_DIR")?,
            runtime_dir: absolute(values, "MFN_RUNTIME_DIR")?,
            auth_token_file: absolute(values, "MFN_AUTH_TOKEN_FILE")?,
            api_bind,
            api_port: parse_api_port(values.get("MFN_API_PORT"))?,
            cors_origins: parse_origins(values.get("MFN_CORS_ORIGINS"))?,
            control_checkpoint_deadline: parse_checkpoint_deadline(
                values.get(CONTROL_CHECKPOINT_DEADLINE_KEY),
            )?,
            embedders_file: optional_absolute(values, "MFN_EMBEDDERS_FILE")?,
            dsr_mapping: parse_dsr_mapping(values.get(DSR_MAPPING_KEY))?,
            dsr_mapping_mismatch: parse_dsr_mapping_mismatch(values.get(DSR_MAPPING_MISMATCH_KEY))?,
            topology_mode: gateway.topology_mode,
            tls_cert_file: gateway.tls_cert_file,
            tls_key_file: gateway.tls_key_file,
            tls_ca_file: gateway.tls_ca_file,
            tls_crl_file: gateway.tls_crl_file,
            peers_file: gateway.peers_file,
            peer_max_inflight: gateway.peer_max_inflight,
            allow_remote_embedders: gateway.allow_remote_embedders,
        })
    }
}

struct GatewayOptions {
    topology_mode: TopologyMode,
    tls_cert_file: Option<PathBuf>,
    tls_key_file: Option<PathBuf>,
    tls_ca_file: Option<PathBuf>,
    tls_crl_file: Option<PathBuf>,
    peers_file: Option<PathBuf>,
    peer_max_inflight: usize,
    allow_remote_embedders: bool,
}

fn parse_gateway_options(values: &BTreeMap<String, String>) -> Result<GatewayOptions> {
    let options = GatewayOptions {
        topology_mode: parse_topology_mode(values.get("MFN_TOPOLOGY_MODE"))?,
        tls_cert_file: optional_absolute(values, "MFN_TLS_CERT_FILE")?,
        tls_key_file: optional_absolute(values, "MFN_TLS_KEY_FILE")?,
        tls_ca_file: optional_absolute(values, "MFN_TLS_CA_FILE")?,
        tls_crl_file: optional_absolute(values, "MFN_TLS_CRL_FILE")?,
        peers_file: optional_absolute(values, "MFN_PEERS_FILE")?,
        peer_max_inflight: parse_peer_max_inflight(values.get("MFN_PEER_MAX_INFLIGHT"))?,
        allow_remote_embedders: parse_bool_flag(
            values.get("MFN_ALLOW_REMOTE_EMBEDDERS"),
            "MFN_ALLOW_REMOTE_EMBEDDERS",
        )?,
    };
    validate_gateway_options(&options)?;
    Ok(options)
}

fn validate_gateway_options(options: &GatewayOptions) -> Result<()> {
    if options.tls_cert_file.is_some() != options.tls_key_file.is_some() {
        return Err(ContractError::Config(
            "MFN_TLS_CERT_FILE and MFN_TLS_KEY_FILE must be paired",
        ));
    }
    if options.tls_crl_file.is_some() && options.tls_ca_file.is_none() {
        return Err(ContractError::Config(
            "MFN_TLS_CRL_FILE requires MFN_TLS_CA_FILE",
        ));
    }
    if options.topology_mode != TopologyMode::Standalone
        && (options.tls_cert_file.is_none()
            || options.tls_key_file.is_none()
            || options.tls_ca_file.is_none()
            || options.peers_file.is_none())
    {
        return Err(ContractError::Config(
            "non-standalone MFN_TOPOLOGY_MODE requires MFN_TLS_CERT_FILE, MFN_TLS_KEY_FILE, MFN_TLS_CA_FILE and MFN_PEERS_FILE",
        ));
    }
    Ok(())
}

impl RuntimeConfig {
    pub fn layer_data_dir(&self, layer: u8) -> Result<PathBuf> {
        validate_layer(layer)?;
        Ok(self.data_dir.join(format!("layer{layer}")))
    }

    pub fn layer_socket_path(&self, layer: u8) -> Result<PathBuf> {
        validate_layer(layer)?;
        Ok(self.runtime_dir.join(format!("layer{layer}.sock")))
    }
}

fn absolute(values: &BTreeMap<String, String>, key: &'static str) -> Result<PathBuf> {
    clean_absolute(values.get(key).ok_or(ContractError::Config(key))?, key)
}

fn optional_absolute(
    values: &BTreeMap<String, String>,
    key: &'static str,
) -> Result<Option<PathBuf>> {
    values
        .get(key)
        .map(|value| clean_absolute(value, key))
        .transpose()
}

fn clean_absolute(value: &str, key: &'static str) -> Result<PathBuf> {
    let path = PathBuf::from(value);
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(ContractError::Config(key));
    }
    Ok(path)
}

fn parse_api_port(value: Option<&String>) -> Result<u16> {
    value
        .map_or("8080", String::as_str)
        .parse::<u16>()
        .ok()
        .filter(|&port| port != 0)
        .ok_or(ContractError::Config("MFN_API_PORT"))
}

fn parse_checkpoint_deadline(value: Option<&String>) -> Result<Duration> {
    let Some(text) = value else {
        return Ok(DEFAULT_CONTROL_CHECKPOINT_DEADLINE);
    };
    text.parse::<u64>()
        .ok()
        .filter(|seconds| CONTROL_CHECKPOINT_DEADLINE_SECONDS.contains(seconds))
        .map(Duration::from_secs)
        .ok_or(ContractError::Config(CONTROL_CHECKPOINT_DEADLINE_KEY))
}

fn parse_dsr_mapping(value: Option<&String>) -> Result<DsrMapping> {
    match value.map(String::as_str) {
        None | Some("grown") => Ok(DsrMapping::Grown),
        Some("sparse") => Ok(DsrMapping::Sparse),
        Some("linear") => Ok(DsrMapping::Linear),
        Some("mlp") => Ok(DsrMapping::Mlp),
        Some(_) => Err(ContractError::Config(DSR_MAPPING_KEY)),
    }
}

fn parse_dsr_mapping_mismatch(value: Option<&String>) -> Result<DsrMappingMismatch> {
    match value.map(String::as_str) {
        None | Some("refuse") => Ok(DsrMappingMismatch::Refuse),
        Some("discard") => Ok(DsrMappingMismatch::Discard),
        Some(_) => Err(ContractError::Config(DSR_MAPPING_MISMATCH_KEY)),
    }
}

fn parse_topology_mode(value: Option<&String>) -> Result<TopologyMode> {
    match value.map(String::as_str) {
        None | Some("standalone") => Ok(TopologyMode::Standalone),
        Some("hub") => Ok(TopologyMode::Hub),
        Some("spoke") => Ok(TopologyMode::Spoke),
        Some("peer") => Ok(TopologyMode::Peer),
        Some(_) => Err(ContractError::Config("MFN_TOPOLOGY_MODE")),
    }
}

fn parse_peer_max_inflight(value: Option<&String>) -> Result<usize> {
    let Some(text) = value else {
        return Ok(DEFAULT_PEER_MAX_INFLIGHT);
    };
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ContractError::Config("MFN_PEER_MAX_INFLIGHT"));
    }
    text.parse::<usize>()
        .ok()
        .filter(|count| PEER_MAX_INFLIGHT_RANGE.contains(count))
        .ok_or(ContractError::Config("MFN_PEER_MAX_INFLIGHT"))
}

fn parse_bool_flag(value: Option<&String>, key: &'static str) -> Result<bool> {
    match value.map(String::as_str) {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err(ContractError::Config(key)),
    }
}

fn validate_layer(layer: u8) -> Result<()> {
    if !(1..=5).contains(&layer) {
        return Err(ContractError::Config("layer outside 1..5"));
    }
    Ok(())
}

fn validate_bind(bind: IpAddr, container: Option<&String>, has_tls: bool) -> Result<()> {
    let _ = parse_bool_flag(container, "MFN_CONTAINER_NETWORK")?;
    if !bind.is_loopback() && !has_tls {
        return Err(ContractError::Config(
            "non-loopback MFN_API_BIND requires MFN_TLS_CERT_FILE and MFN_TLS_KEY_FILE",
        ));
    }
    Ok(())
}

fn parse_origins(value: Option<&String>) -> Result<Vec<String>> {
    let text = value.map_or("", String::as_str);
    if text.is_empty() {
        return Ok(vec![]);
    }
    text.split(',')
        .map(|origin| validate_origin(origin.trim()))
        .collect()
}

fn validate_origin(origin: &str) -> Result<String> {
    if origin
        .bytes()
        .any(|byte| !(33..=126).contains(&byte) || byte == b'*' || byte == b'\\')
    {
        return Err(ContractError::Config("invalid CORS origin"));
    }
    let parsed =
        url::Url::parse(origin).map_err(|_| ContractError::Config("invalid CORS origin"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
    {
        return Err(ContractError::Config("invalid CORS origin"));
    }
    Ok(parsed.origin().ascii_serialization())
}
