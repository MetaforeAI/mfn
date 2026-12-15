use super::{ContractError, Result};
use serde::{Deserialize, Serialize};

/// Canonical retention policy. Default means no automatic deletion.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    #[serde(default)]
    pub pinned: bool,
    pub expires_at_us: Option<u64>,
}

impl Retention {
    pub fn validate(&self) -> Result<()> {
        if self.pinned && self.expires_at_us.is_some() {
            return Err(ContractError::Retention(
                "pin and expiry are mutually exclusive",
            ));
        }
        Ok(())
    }

    pub fn expired_at(&self, now_us: u64) -> bool {
        !self.pinned && self.expires_at_us.is_some_and(|expiry| now_us >= expiry)
    }
}
