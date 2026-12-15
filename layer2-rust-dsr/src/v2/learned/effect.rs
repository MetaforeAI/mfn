//! The journal effect of one learn: the absolute rows the event changed and
//! the keys it removed, as canonical padded base64 strings, plus the
//! SHA-256 of the request. The request's embeddings themselves are never
//! journalled; replay installs these rows and learns nothing.
use super::super::mapping::Delta;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};

/// Bytes carried as one canonical padded base64 string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::v2) struct Bytes(pub Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let bytes = STANDARD.decode(&text).map_err(D::Error::custom)?;
        if STANDARD.encode(&bytes) != text {
            return Err(D::Error::custom("non-canonical base64"));
        }
        Ok(Self(bytes))
    }
}

/// One absolute row of a mapping.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::v2) struct RowValue {
    pub key: Bytes,
    pub value: Bytes,
}

/// What one learn wrote: rows (header first, keys ascending), removed keys
/// (ascending) and the hex SHA-256 of the request it came from.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::v2) struct MappingEffect {
    pub request_sha256: String,
    pub rows: Vec<RowValue>,
    pub deleted: Vec<Bytes>,
}

/// Base64 length of `bytes` bytes.
fn encoded(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4
}

impl MappingEffect {
    pub fn new(request_sha256: String, delta: Delta) -> Self {
        let rows = delta.put.into_iter().map(|(key, value)| RowValue {
            key: Bytes(key),
            value: Bytes(value),
        });
        Self {
            request_sha256,
            rows: rows.collect(),
            deleted: delta.delete.into_iter().map(Bytes).collect(),
        }
    }

    pub fn delta(&self) -> Delta {
        let rows = self.rows.iter();
        Delta {
            put: rows
                .map(|row| (row.key.0.clone(), row.value.0.clone()))
                .collect(),
            delete: self.deleted.iter().map(|key| key.0.clone()).collect(),
        }
    }

    /// An upper bound on this effect's JSON bytes, computed without encoding.
    pub fn json_bytes(&self) -> usize {
        let rows = self.rows.iter();
        let rows: usize = rows
            .map(|row| encoded(row.key.0.len()) + encoded(row.value.0.len()) + 24)
            .sum();
        let deleted: usize = self
            .deleted
            .iter()
            .map(|key| encoded(key.0.len()) + 3)
            .sum();
        rows + deleted + self.request_sha256.len() + 256
    }
}
