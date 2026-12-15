//! Durable, explicitly released source pins; disconnect never deletes a lease.
use crate::{
    files, manifest, segments::Disk, CommitBoundary, Journal, Manifest, PersistenceError, Result,
    SnapshotFile,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointLease {
    pub lease_id: Uuid,
    pub boundary: CommitBoundary,
    pub manifest: Manifest,
    pub active_file: SnapshotFile,
    pub sha256: [u8; 32],
}

impl CheckpointLease {
    pub fn validate(&self) -> Result<()> {
        self.manifest.validate()?;
        if self.lease_id.is_nil()
            || self.boundary.store_generation != self.manifest.body.store_generation
            || self.boundary.sequence.checked_add(1)
                != Some(self.manifest.body.active_starting_sequence)
            || self.active_file.bytes != 24
            || self.active_file.path != self.manifest.body.active_path
        {
            return Err(PersistenceError::Corrupt(
                "checkpoint lease identity/boundary",
            ));
        }
        let mut expected = self.clone();
        expected.sha256 = [0; 32];
        if self.sha256 != mfn_core::v2::canonical_intent_hash(&serde_json::to_value(expected)?)? {
            return Err(PersistenceError::Corrupt("checkpoint lease checksum"));
        }
        Ok(())
    }
}

impl Journal {
    pub fn pin_checkpoint(&self, lease_id: Uuid) -> Result<CheckpointLease> {
        self.pin_checkpoint_until(
            lease_id,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        )
    }
}

impl Journal {
    pub fn pin_checkpoint_until(
        &self,
        lease_id: Uuid,
        deadline: std::time::Instant,
    ) -> Result<CheckpointLease> {
        if lease_id.is_nil() {
            return Err(PersistenceError::Config("nil checkpoint lease"));
        }
        {
            let state = self.shared.lock_until(deadline)?;
            if state.failed || state.closing {
                return Err(PersistenceError::WriterFailed);
            }
        }
        let mut disk = crate::state::lock_until(&self.disk, deadline)?;
        let directory = pin_directory(&disk.directory)?;
        let path = directory.join(format!("{lease_id}.json"));
        if path.try_exists()? {
            let lease = read_lease(&path)?;
            if lease.lease_id != lease_id || lease.boundary.store_generation != self.generation {
                return Err(PersistenceError::Corrupt(
                    "existing lease identity/generation",
                ));
            }
            return Ok(lease);
        }
        if read_pins(&directory)?.len() >= 128 {
            return Err(PersistenceError::PinCapacity);
        }
        crate::state::check_deadline(deadline)?;
        disk.seal()?;
        let lease = create_lease(&disk, lease_id)?;
        crate::state::check_deadline(deadline)?;
        manifest::io::atomic_write(
            &directory,
            &format!("{lease_id}.json"),
            &mfn_core::v2::bounded_json(&lease, 1024 * 1024)?,
        )?;
        Ok(lease)
    }
}

impl Journal {
    pub fn release_checkpoint(&self, lease_id: Uuid) -> Result<()> {
        self.release_checkpoint_until(
            lease_id,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        )
    }

    pub fn release_checkpoint_until(
        &self,
        lease_id: Uuid,
        deadline: std::time::Instant,
    ) -> Result<()> {
        if lease_id.is_nil() {
            return Err(PersistenceError::Config("nil checkpoint lease"));
        }
        let mut disk = crate::state::lock_until(&self.disk, deadline)?;
        let directory = pin_directory(&disk.directory)?;
        let path = directory.join(format!("{lease_id}.json"));
        if path.try_exists()? {
            let lease = read_lease(&path)?;
            if lease.lease_id != lease_id {
                return Err(PersistenceError::Corrupt("lease filename"));
            }
            let mut body = disk.manifest.body.clone();
            if !body
                .retired_files
                .iter()
                .any(|file| file.path == lease.active_file.path)
            {
                body.retired_files.push(lease.active_file);
                disk.install(Manifest::new(body)?)?;
            }
            std::fs::remove_file(&path)?;
            manifest::sync_directory(&directory)?;
        }
        collect(&mut disk)
    }
}

pub(super) fn collect(disk: &mut Disk) -> Result<()> {
    let directory = pin_directory(&disk.directory)?;
    let mut protected = HashSet::new();
    for pin in read_pins(&directory)? {
        if pin.boundary.store_generation != disk.manifest.body.store_generation {
            return Err(PersistenceError::Corrupt("foreign checkpoint lease"));
        }
        protected.insert(pin.active_file.path);
        protected.extend(
            pin.manifest
                .body
                .sealed_segments
                .into_iter()
                .map(|s| s.file.path),
        );
        if let Some(snapshot) = pin.manifest.body.snapshot {
            protected.insert(snapshot.file.path);
        }
    }
    let mut body = disk.manifest.body.clone();
    let mut retained = Vec::new();
    for file in std::mem::take(&mut body.retired_files) {
        if protected.contains(&file.path) {
            retained.push(file);
            continue;
        }
        let path = disk.directory.join(&file.path);
        if !path.try_exists()? {
            continue;
        }
        if manifest::digest_file(&disk.directory, &file.path)? != file {
            return Err(PersistenceError::Corrupt(
                "retired file changed before collection",
            ));
        }
        std::fs::remove_file(path)?;
    }
    body.retired_files = retained;
    let next = Manifest::new(body)?;
    disk.install(next)?;
    Ok(())
}

/// Where a store keeps its leases.
pub(crate) const PIN_DIRECTORY: &str = "pins";

fn pin_directory(root: &Path) -> Result<PathBuf> {
    let path = root.join(PIN_DIRECTORY);
    files::private_directory(&path)?;
    Ok(path)
}

fn read_lease(path: &Path) -> Result<CheckpointLease> {
    let bytes = manifest::read_bytes(path, 1024 * 1024)?;
    let lease: CheckpointLease = serde_json::from_value(mfn_core::v2::strict_json(&bytes)?)?;
    lease.validate()?;
    Ok(lease)
}

fn read_pins(directory: &Path) -> Result<Vec<CheckpointLease>> {
    let mut pins = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or(PersistenceError::Corrupt("pin filename"))?;
        if name.starts_with("pending-") {
            continue;
        } // Unpublished candidate is never a pin.
        let id = name
            .strip_suffix(".json")
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or(PersistenceError::Corrupt("pin filename"))?;
        let pin = read_lease(&path)?;
        if pin.lease_id != id {
            return Err(PersistenceError::Corrupt("pin identity mismatch"));
        }
        if pins.len() >= 128 {
            return Err(PersistenceError::Capacity);
        }
        pins.push(pin);
    }
    Ok(pins)
}

fn create_lease(disk: &Disk, lease_id: Uuid) -> Result<CheckpointLease> {
    let mut body = disk.manifest.body.clone();
    body.retired_files.clear();
    body.active_path = format!("pin-wal-{}.v2", Uuid::new_v4());
    let mut file = files::private_file(&disk.directory.join(&body.active_path), true)?;
    file.write_all(crate::frame::MAGIC)?;
    file.write_all(disk.manifest.body.store_generation.as_bytes())?;
    file.sync_all()?;
    manifest::sync_directory(&disk.directory)?;
    let active_file = manifest::digest_file(&disk.directory, &body.active_path)?;
    let manifest = Manifest::new(body)?;
    let boundary = CommitBoundary {
        store_generation: disk.manifest.body.store_generation,
        sequence: disk.sequence,
    };
    let mut lease = CheckpointLease {
        lease_id,
        boundary,
        manifest,
        active_file,
        sha256: [0; 32],
    };
    lease.sha256 = mfn_core::v2::canonical_intent_hash(&serde_json::to_value(&lease)?)?;
    lease.validate()?;
    Ok(lease)
}
