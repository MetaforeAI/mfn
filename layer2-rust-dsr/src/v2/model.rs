use super::{Result, StoreError};
use mfn_core::v2::{DsrMapping, DsrMappingMismatch, MAX_CANONICAL_BYTES};
use mfn_persistence::JournalConfig;
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct StoreConfig {
    pub max_canonical_bytes: usize,
    pub journal: JournalConfig,
    /// Native owners MUST share the same private engine root for snapshot exclusion.
    pub engine_root: Option<std::path::PathBuf>,
    /// Layer 2's learned mapping (`MFN_DSR_MAPPING`): the variant every
    /// caller vector pool learns with.
    pub mapping: DsrMapping,
    /// What a store holding a mapping the configured one cannot use does at
    /// open (`MFN_DSR_MAPPING_MISMATCH`): refuse, or discard that learned state.
    pub mapping_mismatch: DsrMappingMismatch,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            max_canonical_bytes: MAX_CANONICAL_BYTES,
            journal: JournalConfig::default(),
            engine_root: None,
            mapping: DsrMapping::default(),
            mapping_mismatch: DsrMappingMismatch::Refuse,
        }
    }
}

impl StoreConfig {
    pub(super) fn validate(&self) -> Result<()> {
        if self.max_canonical_bytes < 1024 || self.max_canonical_bytes > MAX_CANONICAL_BYTES {
            return Err(StoreError::Capacity);
        }
        self.journal.validate()?;
        if self.journal.owner != "journal" && self.journal.owner != "layer2" {
            return Err(StoreError::Contract(mfn_core::v2::ContractError::Config(
                "DSR requires layer2 owner",
            )));
        }
        Ok(())
    }
}

/// What `stats.get` reports of the store: pools and the charge. Layer 2
/// keeps no records, so it has none to count.
#[derive(Debug, Clone, Serialize)]
pub struct StoreStats {
    pub pools: usize,
    pub charged_bytes: usize,
    pub maximum_bytes: usize,
}
