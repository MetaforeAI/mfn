use super::{budget, Result, StoreError};
use mfn_core::v2::MAX_CANONICAL_BYTES;
use mfn_persistence::JournalConfig;
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct StoreConfig {
    pub max_canonical_bytes: usize,
    /// The shape budget a new pool is given; fixed for the pool's life.
    pub pool_budget_bytes: usize,
    pub journal: JournalConfig,
    pub engine_root: Option<std::path::PathBuf>,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            max_canonical_bytes: MAX_CANONICAL_BYTES,
            pool_budget_bytes: budget::DEFAULT_POOL_BUDGET,
            journal: JournalConfig::default(),
            engine_root: None,
        }
    }
}

impl StoreConfig {
    pub(super) fn validate(&self) -> Result<()> {
        if self.max_canonical_bytes < 1024 || self.max_canonical_bytes > MAX_CANONICAL_BYTES {
            return Err(StoreError::Capacity);
        }
        if !budget::valid_budget(self.pool_budget_bytes) {
            return Err(StoreError::Capacity);
        }
        self.journal.validate()?;
        if self.journal.max_events > 1024 || self.journal.max_bytes > 64 * 1024 * 1024 {
            return Err(StoreError::Capacity);
        }
        if !["journal", "layer5"].contains(&self.journal.owner.as_str()) {
            return Err(StoreError::InvalidRecord);
        }
        Ok(())
    }
}

/// Totals over every pool. `charged_bytes` is what the stored shapes are
/// charged; `reserved_bytes` what the pools reserve (their budgets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StoreStats {
    pub pools: usize,
    pub shapes: usize,
    pub observations: u64,
    pub evicted: u64,
    pub charged_bytes: usize,
    pub reserved_bytes: usize,
    pub maximum_bytes: usize,
}
