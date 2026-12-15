use std::{
    fs::{DirBuilder, Metadata},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Component, Path, PathBuf},
};

/// Reject symlink ancestors and untrusted writable parents. Same-UID processes
/// are within this internal service's trust boundary. No permissions are loosened.
pub(super) fn private(path: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(path.is_absolute(), "Runtime paths must be absolute");
    let mut current = PathBuf::from("/");
    for component in path.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(name) => current.push(name),
            _ => anyhow::bail!("Runtime paths must be normalized"),
        }
        let metadata = inspect_or_create(&current)?;
        anyhow::ensure!(
            metadata.is_dir(),
            "Directory symlinks and non-directories are forbidden"
        );
        trusted_parent(&metadata)?;
    }
    let metadata = std::fs::symlink_metadata(path)?;
    anyhow::ensure!(
        metadata.uid() == uid() && metadata.mode() & 0o077 == 0,
        "Service directories must be owned and private"
    );
    Ok(())
}

fn inspect_or_create(path: &Path) -> anyhow::Result<Metadata> {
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

fn trusted_parent(metadata: &Metadata) -> anyhow::Result<()> {
    let owner = metadata.uid();
    anyhow::ensure!(owner == uid() || owner == 0, "Untrusted directory owner");
    let public_write = metadata.mode() & 0o022 != 0;
    let root_sticky = owner == 0 && metadata.mode() & 0o1000 != 0;
    anyhow::ensure!(
        !public_write || root_sticky,
        "Untrusted writable directory ancestor"
    );
    Ok(())
}

pub(super) fn uid() -> u32 {
    // SAFETY: geteuid has no pointer arguments or preconditions.
    unsafe { libc::geteuid() }
}
