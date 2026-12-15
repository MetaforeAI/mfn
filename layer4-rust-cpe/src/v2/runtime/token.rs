use super::directory;
use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

/// Validate the shared API secret at startup, but do not retain it in a Unix
/// layer that authenticates by filesystem ownership and peer credentials.
pub(super) fn validate(path: &Path) -> anyhow::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Missing token directory"))?;
    directory::private(parent)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    anyhow::ensure!(
        metadata.is_file()
            && metadata.nlink() == 1
            && metadata.uid() == directory::uid()
            && metadata.mode() & 0o077 == 0,
        "Token must be an owned private regular file"
    );
    anyhow::ensure!(metadata.len() <= 4096, "Token file exceeds limit");
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() <= 4096, "Token file exceeds limit");
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    let valid = bytes.len() >= 32 && bytes.iter().all(|byte| (33..=126).contains(byte));
    // Best effort clearing; no token value is ever included in errors or logs.
    bytes.fill(0);
    anyhow::ensure!(
        valid,
        "Token must contain 32..4096 non-whitespace ASCII bytes"
    );
    Ok(())
}
