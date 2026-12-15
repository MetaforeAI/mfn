use super::{Manifest, SnapshotFile};
use crate::{files, PersistenceError, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

const MANIFEST_LIMIT: usize = 1024 * 1024;
/// An atomic write's temporary is `pending-<UUID>`, the UUID hyphenated and
/// lower case; no other writer of an owner's directory uses that name.
const TEMPORARY: &str = "pending-";

pub(crate) fn read_bytes(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut file = files::private_file(path, false)?;
    if file.metadata()?.len() > limit as u64 {
        return Err(PersistenceError::Corrupt("metadata file size"));
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(PersistenceError::Capacity);
    }
    Ok(bytes)
}

pub(crate) fn load(directory: &Path) -> Result<Manifest> {
    let bytes = read_bytes(&directory.join("manifest.v2.json"), MANIFEST_LIMIT)?;
    let value = mfn_core::v2::strict_json(&bytes)?;
    let manifest: Manifest = serde_json::from_value(value)?;
    manifest.validate()?;
    Ok(manifest)
}

pub(crate) fn publish(directory: &Path, manifest: &Manifest) -> Result<()> {
    manifest.validate()?;
    let bytes = mfn_core::v2::bounded_json(manifest, MANIFEST_LIMIT)?;
    atomic_write_steps(directory, "manifest.v2.json", &bytes, |stage| {
        #[cfg(test)]
        crate::tests::checkpoint::publication::crash_hook(manifest, stage);
        #[cfg(not(test))]
        let _ = stage;
    })
}

pub(crate) fn atomic_write(directory: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    atomic_write_steps(directory, name, bytes, |_| {})
}

fn atomic_write_steps(
    directory: &Path,
    name: &str,
    bytes: &[u8],
    mut step: impl FnMut(&str),
) -> Result<()> {
    super::validate::safe_name(name)?;
    let _: serde_json::Value = mfn_core::v2::strict_json(bytes)
        .map_err(|_| PersistenceError::Corrupt("metadata encoding exceeds recovery bounds"))?;
    let candidate = directory.join(format!("{TEMPORARY}{}", uuid::Uuid::new_v4().hyphenated()));
    let mut file = files::private_file(&candidate, true)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    step("candidate_synced");
    std::fs::rename(candidate, directory.join(name))?;
    step("root_replaced");
    sync_directory(directory)?;
    step("directory_synced");
    Ok(())
}

pub(crate) fn digest_file(directory: &Path, name: &str) -> Result<SnapshotFile> {
    super::validate::safe_name(name)?;
    let mut file = files::private_file(&directory.join(name), false)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0;
    loop {
        let length = file.read(&mut buffer)?;
        if length == 0 {
            break;
        }
        hash.update(&buffer[..length]);
        bytes += length as u64;
    }
    Ok(SnapshotFile {
        path: name.to_owned(),
        bytes,
        sha256: hash.finalize().into(),
    })
}

pub(crate) fn sync_directory(directory: &Path) -> Result<()> {
    File::open(directory)?.sync_all()?;
    Ok(())
}

/// Exactly the name `atomic_write_steps` gives its temporary.
fn is_temporary(name: &str) -> bool {
    name.strip_prefix(TEMPORARY).is_some_and(|id| {
        uuid::Uuid::try_parse(id).is_ok_and(|uuid| uuid.hyphenated().to_string() == id)
    })
}

/// At open, under the writer lock: removes the temporaries of atomic writes
/// a killed process left in `directory`, regular files named exactly as
/// `atomic_write_steps` names them. A missing directory holds none; nothing
/// else is touched. What cannot be removed stays and is answered, each as
/// `<shown><name>: <error>`, so that the next open tries again.
pub(crate) fn collect_temporaries(directory: &Path, shown: &str) -> Vec<String> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => return vec![format!("{shown}: {error}")],
    };
    let mut failures = Vec::new();
    let mut removed = false;
    for entry in entries {
        match remove_temporary(entry) {
            Ok(gone) => removed |= gone,
            Err(failure) => failures.push(format!("{shown}{failure}")),
        }
    }
    if let Err(error) = removed.then(|| sync_directory(directory)).transpose() {
        failures.push(format!("{shown}: {error}"));
    }
    failures
}

/// Removes `entry` if it is an atomic write's temporary; whether it did.
fn remove_temporary(
    entry: std::io::Result<std::fs::DirEntry>,
) -> std::result::Result<bool, String> {
    let entry = entry.map_err(|error| format!(": {error}"))?;
    let name = entry.file_name().to_string_lossy().into_owned();
    if !is_temporary(&name) {
        return Ok(false);
    }
    let kind = entry
        .file_type()
        .map_err(|error| format!("{name}: {error}"))?;
    if !kind.is_file() {
        return Ok(false);
    }
    std::fs::remove_file(entry.path()).map_err(|error| format!("{name}: {error}"))?;
    Ok(true)
}
