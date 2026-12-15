//! Shared filesystem checks for native and embedded persistence callers.
use crate::{PersistenceError, Result};
use std::{
    fs::{DirBuilder, Metadata},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Component, Path, PathBuf},
};

pub(crate) fn private_directory(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err(PersistenceError::Config("data directory must be absolute"));
    }
    let mut current = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(name) => current.push(name),
            _ => {
                return Err(PersistenceError::Config(
                    "data directory must be normalized",
                ))
            }
        }
        let metadata = inspect(&current)?;
        if !metadata.is_dir() {
            return Err(PersistenceError::Config("directory symlink/non-directory"));
        }
        trusted_parent(&metadata)?;
    }
    let metadata = std::fs::symlink_metadata(path)?;
    let uid = unsafe { libc::geteuid() };
    if metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(PersistenceError::Config(
            "data directory must be owned and private",
        ));
    }
    Ok(())
}

fn inspect(path: &Path) -> Result<Metadata> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            DirBuilder::new().mode(0o700).create(path)?;
            if let Some(parent) = path.parent() {
                std::fs::File::open(parent)?.sync_all()?;
            }
            Ok(std::fs::symlink_metadata(path)?)
        }
        Err(error) => Err(error.into()),
    }
}

fn trusted_parent(metadata: &Metadata) -> Result<()> {
    let uid = unsafe { libc::geteuid() };
    let owner = metadata.uid();
    let writable = metadata.mode() & 0o022 != 0;
    let root_sticky = owner == 0 && metadata.mode() & 0o1000 != 0;
    if owner != uid && owner != 0 || writable && !root_sticky {
        return Err(PersistenceError::Config("untrusted directory ancestor"));
    }
    Ok(())
}
