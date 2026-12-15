use super::{ContractError, Result};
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
];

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
        validate_bind(api_bind, values.get("MFN_CONTAINER_NETWORK"))?;
        let api_port = parse_api_port(values.get("MFN_API_PORT"))?;
        let dsr_mapping = parse_dsr_mapping(values.get(DSR_MAPPING_KEY))?;
        let dsr_mapping_mismatch =
            parse_dsr_mapping_mismatch(values.get(DSR_MAPPING_MISMATCH_KEY))?;
        Ok(Self {
            data_dir: absolute(values, "MFN_DATA_DIR")?,
            runtime_dir: absolute(values, "MFN_RUNTIME_DIR")?,
            auth_token_file: absolute(values, "MFN_AUTH_TOKEN_FILE")?,
            api_bind,
            api_port,
            cors_origins: parse_origins(values.get("MFN_CORS_ORIGINS"))?,
            control_checkpoint_deadline: parse_checkpoint_deadline(
                values.get(CONTROL_CHECKPOINT_DEADLINE_KEY),
            )?,
            embedders_file: values
                .get("MFN_EMBEDDERS_FILE")
                .map(|value| clean_absolute(value, "MFN_EMBEDDERS_FILE"))
                .transpose()?,
            dsr_mapping,
            dsr_mapping_mismatch,
        })
    }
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

fn validate_layer(layer: u8) -> Result<()> {
    if !(1..=5).contains(&layer) {
        return Err(ContractError::Config("layer outside 1..5"));
    }
    Ok(())
}

fn validate_bind(bind: IpAddr, container: Option<&String>) -> Result<()> {
    let container_network = match container.map(String::as_str) {
        None | Some("false") => false,
        Some("true") => true,
        _ => return Err(ContractError::Config("MFN_CONTAINER_NETWORK")),
    };
    if !bind.is_loopback() && !(container_network && bind.is_unspecified()) {
        return Err(ContractError::Config(
            "non-loopback binding requires explicit container network",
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
