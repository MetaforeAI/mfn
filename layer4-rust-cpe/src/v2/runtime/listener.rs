use super::directory;
use std::{
    fs::{File, OpenOptions},
    io::ErrorKind,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixListener,
    },
    path::{Path, PathBuf},
};

pub(super) struct OwnedListener {
    pub listener: tokio::net::UnixListener,
    _lease: Lease,
}

struct Lease {
    path: PathBuf,
    device: u64,
    inode: u64,
    _lock: File,
}

impl OwnedListener {
    pub fn bind(path: &Path) -> anyhow::Result<Self> {
        let bytes = path.as_os_str().as_bytes();
        anyhow::ensure!(
            bytes.len() < 108 && !bytes.contains(&0),
            "Unix socket path exceeds platform limit"
        );
        directory::private(
            path.parent()
                .ok_or_else(|| anyhow::anyhow!("Missing socket directory"))?,
        )?;
        let lock = ownership_lock(path)?;
        remove_stale(path)?;
        let listener = UnixListener::bind(path)?;
        let metadata = std::fs::symlink_metadata(path)?;
        let lease = Lease {
            path: path.into(),
            device: metadata.dev(),
            inode: metadata.ino(),
            _lock: lock,
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener: tokio::net::UnixListener::from_std(listener)?,
            _lease: lease,
        })
    }
}

fn ownership_lock(path: &Path) -> anyhow::Result<File> {
    let lock_path = path.with_extension("sock.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock_path)?;
    let metadata = file.metadata()?;
    anyhow::ensure!(
        metadata.is_file()
            && metadata.nlink() == 1
            && metadata.uid() == directory::uid()
            && metadata.mode() & 0o077 == 0,
        "Invalid socket ownership lock"
    );
    file.try_lock()
        .map_err(|_| anyhow::anyhow!("Socket directory already has a writer"))?;
    Ok(file)
}

fn remove_stale(path: &Path) -> anyhow::Result<()> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        metadata.file_type().is_socket() && metadata.uid() == directory::uid(),
        "Existing socket path is not an owned socket; preserved"
    );
    anyhow::ensure!(
        !super::probe::live(path)?,
        "Existing socket is still live; preserved"
    );
    if matches_identity(path, metadata.dev(), metadata.ino()) {
        std::fs::remove_file(path)?;
    } else {
        anyhow::bail!("Socket changed during ownership check; preserved");
    }
    Ok(())
}

fn matches_identity(path: &Path, device: u64, inode: u64) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.file_type().is_socket()
            && metadata.dev() == device
            && metadata.ino() == inode
            && metadata.uid() == directory::uid()
    })
}

impl Drop for Lease {
    fn drop(&mut self) {
        // Never remove a replacement path, even when it belongs to this UID.
        if matches_identity(&self.path, self.device, self.inode) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
