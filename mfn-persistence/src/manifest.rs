//! Checksummed root publication; a malformed published root is never bypassed.
pub(crate) mod io;
pub(crate) mod validate;
use crate::Result;
pub(crate) use io::{digest_file, load, publish, read_bytes, sync_directory};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub file: SnapshotFile,
    pub starting_sequence: u64,
    pub ending_sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub checkpoint_id: Uuid,
    pub created_at_us: u64,
    pub covered_sequence: u64,
    pub receipt_cutoff_us: u64,
    pub file: SnapshotFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestBody {
    pub version: u8,
    pub intent_encoding: String,
    pub owner: String,
    pub store_generation: Uuid,
    pub snapshot: Option<Snapshot>,
    pub sealed_segments: Vec<Segment>,
    pub active_path: String,
    pub active_starting_sequence: u64,
    pub retired_files: Vec<SnapshotFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub body: ManifestBody,
    pub sha256: [u8; 32],
}

impl Manifest {
    pub(crate) fn new(body: ManifestBody) -> Result<Self> {
        body.validate()?;
        let sha256 = mfn_core::v2::canonical_intent_hash(&serde_json::to_value(&body)?)?;
        Ok(Self { body, sha256 })
    }

    pub fn validate(&self) -> Result<()> {
        let expected = Self::new(self.body.clone())?;
        if self.sha256 != expected.sha256 {
            return Err(crate::PersistenceError::Corrupt("manifest checksum"));
        }
        Ok(())
    }
}
