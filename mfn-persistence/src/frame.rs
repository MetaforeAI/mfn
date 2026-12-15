use super::{PersistenceError, Result};
use mfn_core::v2::{Receipt, MAX_FRAME_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;

pub(crate) const MAGIC: &[u8; 8] = b"MFNWAL2\n";

/// Complete canonical effect of a mutation, including a stable receipt identity.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub receipt: Receipt,
    pub intent_hash: [u8; 32],
    pub payload: Value,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Record {
    Event(Event),
    Commit { sequence: u64, count: usize },
}

/// The one place a frame is admitted, for every owner of a journal: its body is
/// checked by the reader's own strict parse (`mfn_core::v2::frame_json`), so a
/// frame recovery would refuse is never written or acknowledged.
pub(crate) fn encode(record: &Record) -> Result<Vec<u8>> {
    let body = mfn_core::v2::frame_json(record)?;
    if body.is_empty() || body.len() > MAX_FRAME_BYTES {
        return Err(PersistenceError::Capacity);
    }
    let length = body.len() as u32;
    let mut encoded = Vec::with_capacity(body.len() + 12);
    encoded.extend_from_slice(&length.to_le_bytes());
    encoded.extend_from_slice(&(!length).to_le_bytes());
    encoded.extend_from_slice(&crc32fast::hash(&body).to_le_bytes());
    encoded.extend_from_slice(&body);
    Ok(encoded)
}

pub(crate) fn write_group(
    file: &mut std::fs::File,
    batch: &[super::state::Queued],
    sequence: u64,
) -> Result<()> {
    for event in batch {
        file.write_all(&event.frame)?;
    }
    file.write_all(&encode(&Record::Commit {
        sequence,
        count: batch.len(),
    })?)?;
    file.sync_data()?;
    Ok(())
}
