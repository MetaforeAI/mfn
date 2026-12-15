//! Journal effects (WAL) and canonical checkpoint rows, format 2. Format 1 held
//! label observations with their content; it is not migrated and a store holding it
//! refuses to open (`StoreError::RetiredFormat`).
use super::{
    experience::{session_key, validate_session, Experience, Follow},
    graph::{Row, RowKey},
    Result, StoreError,
};
use mfn_core::v2::{
    payload::{PoolDescriptor, TurnSession},
    MemoryId, ReceiptIdentity,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub(super) const FORMAT: u64 = 2;
const RETIRED_FORMAT: u64 = 1;

/// One canonical row: a memory that arrived at `position` of its experience.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RowRecord {
    pub memory_id: MemoryId,
    pub session: TurnSession,
    pub occurred_at_us: u64,
    pub position: u8,
    pub follows: Option<Follow>,
    pub receipt: ReceiptIdentity,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Effect {
    PoolPut {
        pool_id: String,
        descriptor: PoolDescriptor,
    },
    PoolDelete {
        pool_id: String,
    },
    Experienced {
        pool_id: String,
        experience: Arc<Experience>,
    },
    Forget {
        pool_id: String,
        memory_id: MemoryId,
    },
    GuardedForget {
        pool_id: String,
        guard: super::EvidenceGuard,
        receipt: ReceiptIdentity,
    },
    /// Canonical only: one row.
    Row {
        pool_id: String,
        row: RowRecord,
    },
    /// Canonical only, kept under its source so deleting the source finds the row
    /// that follows it: the row of `target` at (`receipt.sequence`, `position`)
    /// follows `source`.
    Pointer {
        pool_id: String,
        source: MemoryId,
        target: MemoryId,
        position: u8,
        receipt: ReceiptIdentity,
    },
}

impl Effect {
    pub fn pool(&self) -> &str {
        match self {
            Self::PoolPut { pool_id, .. }
            | Self::PoolDelete { pool_id }
            | Self::Experienced { pool_id, .. }
            | Self::Forget { pool_id, .. }
            | Self::GuardedForget { pool_id, .. }
            | Self::Row { pool_id, .. }
            | Self::Pointer { pool_id, .. } => pool_id,
        }
    }
}

impl Effect {
    pub fn encode(&self) -> Result<serde_json::Value> {
        let mut value = serde_json::to_value(self)?;
        value["format_version"] = serde_json::json!(FORMAT);
        Ok(value)
    }

    pub fn decode(value: &serde_json::Value) -> Result<Self> {
        match value["format_version"].as_u64() {
            Some(FORMAT) => {}
            Some(RETIRED_FORMAT) => return Err(StoreError::RetiredFormat),
            _ => return Err(StoreError::InvalidRecord),
        }
        let mut canonical = value.clone();
        canonical
            .as_object_mut()
            .ok_or(StoreError::InvalidRecord)?
            .remove("format_version");
        let effect: Self = serde_json::from_value(canonical)?;
        mfn_core::v2::validate_pool_id(effect.pool())?;
        effect.validate()?;
        Ok(effect)
    }
}

impl Effect {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Experienced { experience, .. } => experience.validate(),
            Self::GuardedForget { guard, receipt, .. } => {
                guard.validate()?;
                receipt.validate()?;
                if guard.store_generation != receipt.store_generation {
                    return Err(StoreError::InvalidRecord);
                }
                Ok(())
            }
            Self::Row { row, .. } => row.validate(),
            Self::Pointer {
                source,
                target,
                position,
                receipt,
                ..
            } => {
                receipt.validate()?;
                valid_place(receipt.sequence, *position, source != target)
            }
            _ => Ok(()),
        }
    }
}

fn valid_place(sequence: u64, position: u8, other: bool) -> Result<()> {
    if sequence == 0 || position >= 4 || !other {
        return Err(StoreError::InvalidRecord);
    }
    Ok(())
}

impl RowRecord {
    fn validate(&self) -> Result<()> {
        validate_session(&self.session)?;
        self.receipt.validate()?;
        let other = self
            .follows
            .is_none_or(|follow| follow.memory_id != self.memory_id);
        valid_place(self.receipt.sequence, self.position, other)
    }

    pub fn key(&self) -> RowKey {
        (self.receipt.sequence, self.position)
    }

    pub fn row(&self) -> Row {
        Row {
            memory_id: self.memory_id,
            session: session_key(&self.session),
            occurred_at_us: self.occurred_at_us,
            follows: self.follows,
            receipt: self.receipt,
        }
    }
}

/// The canonical rows and pointers one experience writes.
pub(super) fn rows_of(pool_id: &str, experience: &Experience) -> Vec<Effect> {
    let mut effects = Vec::with_capacity(experience.arrived.len() * 2);
    for (index, &memory_id) in experience.arrived.iter().enumerate() {
        let position = index as u8;
        let follows = experience.follows_at(index);
        if let Some(follow) = follows {
            effects.push(Effect::Pointer {
                pool_id: pool_id.to_owned(),
                source: follow.memory_id,
                target: memory_id,
                position,
                receipt: experience.receipt,
            });
        }
        let row = RowRecord {
            memory_id,
            session: experience.session.clone(),
            occurred_at_us: experience.occurred_at_us,
            position,
            follows,
            receipt: experience.receipt,
        };
        effects.push(Effect::Row {
            pool_id: pool_id.to_owned(),
            row,
        });
    }
    effects
}
