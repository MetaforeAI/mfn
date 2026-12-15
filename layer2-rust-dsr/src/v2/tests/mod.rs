mod format;
mod kill_image;
mod mapping;
mod no_records;
mod pools;
pub(super) mod traces;

use std::os::unix::fs::PermissionsExt;

pub(super) fn directory() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    directory
}
