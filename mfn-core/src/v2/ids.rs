use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use uuid::{Uuid, Variant, Version};

use super::{ContractError, Result, OPERATION_WINDOW_US};

/// Positive u64, represented as a canonical decimal string on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MemoryId(u64);

impl MemoryId {
    pub fn new(value: u64) -> Result<Self> {
        (value != 0)
            .then_some(Self(value))
            .ok_or(ContractError::Identifier("memory_id"))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl Serialize for MemoryId {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for MemoryId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let value = text.parse::<u64>().map_err(de::Error::custom)?;
        let id = Self::new(value).map_err(de::Error::custom)?;
        if text != value.to_string() {
            return Err(de::Error::custom("noncanonical memory ID"));
        }
        Ok(id)
    }
}

/// Timestamped idempotency key. Admission validates its age, not deserialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct OperationId(Uuid);

impl OperationId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }

    pub fn parse(value: &str) -> Result<Self> {
        if value.len() != 36 {
            return Err(ContractError::Identifier("hyphenated UUIDv7 required"));
        }
        let id = Uuid::parse_str(value).map_err(|_| ContractError::Identifier("operation_id"))?;
        if !valid_operation_uuid(id) {
            return Err(ContractError::Identifier("operation_id must be UUIDv7"));
        }
        Ok(Self(id))
    }

    pub fn as_uuid(self) -> Uuid {
        self.0
    }

    pub fn issued_at_us(self) -> Result<u64> {
        if !valid_operation_uuid(self.0) {
            return Err(ContractError::Identifier("operation_id must be UUIDv7"));
        }
        let timestamp = self
            .0
            .get_timestamp()
            .ok_or(ContractError::Identifier("operation_id timestamp"))?;
        let (seconds, nanos) = timestamp.to_unix();
        Ok(seconds.saturating_mul(1_000_000) + u64::from(nanos) / 1_000)
    }
}

impl OperationId {
    /// A deterministic `UUIDv7` sharing this ID's millisecond timestamp; its other bits are
    /// sha256("mfn-derived-operation-v1\0" + this ID + "\0" + label). Composite children and
    /// the events of an owner-side batch use it, so a retry derives the same identities.
    #[must_use]
    pub fn derive(self, label: &str) -> Self {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"mfn-derived-operation-v1\0");
        hash.update(self.0.as_bytes());
        hash.update(b"\0");
        hash.update(label.as_bytes());
        let digest = hash.finalize();
        let mut bytes = *self.0.as_bytes();
        bytes[6..].copy_from_slice(&digest[..10]);
        bytes[6] = 0x70 | (bytes[6] & 0x0f);
        bytes[8] = 0x80 | (bytes[8] & 0x3f);
        Self(Uuid::from_bytes(bytes))
    }
}

impl Default for OperationId {
    fn default() -> Self {
        Self::new()
    }
}

impl OperationId {
    pub fn validate_at(self, now_us: u64) -> Result<()> {
        let issued_us = self.issued_at_us()?;
        if issued_us > now_us.saturating_add(300_000_000) {
            return Err(ContractError::FutureOperation);
        }
        if now_us.saturating_sub(issued_us) > OPERATION_WINDOW_US {
            return Err(ContractError::ExpiredOperation);
        }
        Ok(())
    }
}

pub fn validate_pool_id(value: &str) -> Result<()> {
    let first_ok = value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric);
    let chars_ok = value
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !first_ok || !chars_ok || value.len() > 64 {
        return Err(ContractError::Identifier("pool_id"));
    }
    Ok(())
}

impl<'de> Deserialize<'de> for OperationId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(de::Error::custom)
    }
}

fn valid_operation_uuid(id: Uuid) -> bool {
    id.get_version() == Some(Version::SortRand) && id.get_variant() == Variant::RFC4122
}
