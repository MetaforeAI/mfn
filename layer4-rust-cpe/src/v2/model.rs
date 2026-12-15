use super::{Result, StoreError};
use mfn_core::v2::MAX_CANONICAL_BYTES;
use mfn_persistence::JournalConfig;
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct StoreConfig {
    pub max_canonical_bytes: usize,
    pub journal: JournalConfig,
    pub engine_root: Option<std::path::PathBuf>,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            max_canonical_bytes: MAX_CANONICAL_BYTES,
            journal: JournalConfig::default(),
            engine_root: None,
        }
    }
}

impl StoreConfig {
    pub(super) fn validate(&self) -> Result<()> {
        if !(1024..=MAX_CANONICAL_BYTES).contains(&self.max_canonical_bytes) {
            return Err(StoreError::Capacity);
        }
        self.journal.validate()?;
        if self.journal.owner != "journal" && self.journal.owner != "layer4" {
            return Err(StoreError::InvalidRecord);
        }
        Ok(())
    }
}

/// `memories`: the memory IDs layer 4 keeps anything by (a row of their own or a
/// transition they are the source of); `transitions`: the distinct pool-wide
/// transitions; `sessions`: sessions holding a row; `rows`: one per arrival.
#[derive(Debug, Clone, Serialize)]
pub struct StoreStats {
    pub pools: usize,
    pub memories: usize,
    pub transitions: usize,
    pub sessions: usize,
    pub rows: usize,
    pub charged_bytes: usize,
    pub maximum_bytes: usize,
    pub learned_state: &'static str,
}
