use std::{
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
};

/// A full backlog must not block startup. In-progress or would-block means live,
/// so preserve the path. Only an explicit refusal/missing path permits cleanup.
pub(super) fn live(path: &Path) -> anyhow::Result<bool> {
    // SAFETY: socket has no pointer arguments; the successful FD is owned once.
    let descriptor = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: descriptor is a new live FD returned by socket.
    let socket = unsafe { OwnedFd::from_raw_fd(descriptor) };
    // SAFETY: sockaddr_un is an all-integer C structure; zero initialization is valid.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let bytes = path.as_os_str().as_bytes();
    anyhow::ensure!(
        bytes.len() < address.sun_path.len() && !bytes.contains(&0),
        "Invalid Unix path"
    );
    for (target, byte) in address.sun_path.iter_mut().zip(bytes) {
        *target = *byte as libc::c_char;
    }
    // SAFETY: the initialized address lives for the call, with its exact size.
    let result = unsafe {
        libc::connect(
            socket.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    if result == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ECONNREFUSED | libc::ENOENT) => Ok(false),
        Some(libc::EINPROGRESS | libc::EALREADY | libc::EAGAIN) => Ok(true),
        _ => Err(error.into()),
    }
}
