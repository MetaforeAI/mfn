use super::ManifestBody;
use crate::{PersistenceError, Result};
use std::collections::HashSet;

pub(crate) fn safe_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > 128 || name.contains("..") {
        return Err(PersistenceError::Corrupt("unsafe manifest path"));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
    {
        return Err(PersistenceError::Corrupt("unsafe manifest path"));
    }
    Ok(())
}

impl ManifestBody {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.version != 2 || self.intent_encoding != "MFN-CI2" || self.store_generation.is_nil()
        {
            return Err(PersistenceError::Corrupt("manifest version/identity"));
        }
        safe_name(&self.owner)?;
        wal_name(&self.active_path)?;
        if self.sealed_segments.len() + self.retired_files.len() > 4096 {
            return Err(PersistenceError::Capacity);
        }
        let mut paths = HashSet::from([self.active_path.as_str()]);
        let mut next = self.snapshot.as_ref().map_or(Ok(1), validate_snapshot)?;
        for segment in &self.sealed_segments {
            wal_name(&segment.file.path)?;
            if !paths.insert(&segment.file.path)
                || segment.starting_sequence != next
                || segment.ending_sequence < next
                || segment.file.bytes < 24
            {
                return Err(PersistenceError::Corrupt("segment identity/range"));
            }
            next = segment
                .ending_sequence
                .checked_add(1)
                .ok_or(PersistenceError::Capacity)?;
        }
        if let Some(snapshot) = &self.snapshot {
            if !paths.insert(&snapshot.file.path) {
                return Err(PersistenceError::Corrupt("duplicate snapshot path"));
            }
        }
        for file in &self.retired_files {
            if file.path.starts_with("checkpoint-") {
                checkpoint_name(&file.path)?;
            } else {
                wal_name(&file.path)?;
            }
            if !paths.insert(&file.path) {
                return Err(PersistenceError::Corrupt("duplicate retired path"));
            }
        }
        if self.active_starting_sequence != next {
            return Err(PersistenceError::Corrupt("active starting sequence"));
        }
        Ok(())
    }
}

fn validate_snapshot(snapshot: &super::Snapshot) -> Result<u64> {
    safe_name(&snapshot.file.path)?;
    if snapshot.checkpoint_id.is_nil()
        || snapshot.file.bytes == 0
        || snapshot.file.path != format!("checkpoint-{}.mdb", snapshot.checkpoint_id)
        || snapshot.receipt_cutoff_us > snapshot.created_at_us
    {
        return Err(PersistenceError::Corrupt("snapshot identity/cutoff"));
    }
    snapshot
        .covered_sequence
        .checked_add(1)
        .ok_or(PersistenceError::Capacity)
}

fn wal_name(name: &str) -> Result<()> {
    safe_name(name)?;
    if name == "journal.v2" {
        return Ok(());
    }
    let id = name.strip_suffix(".v2").and_then(|s| {
        s.strip_prefix("wal-")
            .or_else(|| s.strip_prefix("pin-wal-"))
    });
    if !id.is_some_and(|s| uuid::Uuid::parse_str(s).is_ok()) {
        return Err(PersistenceError::Corrupt("invalid WAL file identity"));
    }
    Ok(())
}

fn checkpoint_name(name: &str) -> Result<()> {
    let id = name
        .strip_prefix("checkpoint-")
        .and_then(|s| s.strip_suffix(".mdb"));
    if !id.is_some_and(|s| uuid::Uuid::parse_str(s).is_ok()) {
        return Err(PersistenceError::Corrupt(
            "invalid checkpoint file identity",
        ));
    }
    Ok(())
}
