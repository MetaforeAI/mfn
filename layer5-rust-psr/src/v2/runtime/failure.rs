//! Fixed-cardinality peer/internal classification; never format request contents.
use mfn_binary_protocol::v2::ProtocolError;
use std::io::ErrorKind;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub(super) enum Failure {
    #[error("peer disconnected, unauthorized, timed out or sent invalid input")]
    Peer,
    #[error("internal canonical connection failure")]
    Internal,
}

impl Failure {
    pub fn io(error: std::io::Error) -> Self {
        match error.kind() {
            ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::BrokenPipe
            | ErrorKind::ConnectionAborted
            | ErrorKind::TimedOut
            | ErrorKind::WouldBlock => Self::Peer,
            _ => Self::Internal,
        }
    }
}

impl Failure {
    pub fn protocol(error: ProtocolError) -> Self {
        match error {
            ProtocolError::Io(error) => Self::io(error),
            _ => Self::Peer,
        }
    }
}

impl Failure {
    pub fn decoding(error: anyhow::Error) -> Self {
        if error.is::<ProtocolError>()
            || matches!(
                error.downcast_ref::<crate::v2::StoreError>(),
                Some(crate::v2::StoreError::Deadline)
            )
        {
            Self::Peer
        } else {
            Self::Internal
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_peer_and_transport_closure_do_not_hide_internal_failures() {
        assert_eq!(
            Failure::protocol(ProtocolError::InvalidLength(0)),
            Failure::Peer
        );
        assert_eq!(Failure::io(ErrorKind::BrokenPipe.into()), Failure::Peer);
        assert_eq!(
            Failure::io(ErrorKind::OutOfMemory.into()),
            Failure::Internal
        );
        assert_eq!(
            Failure::decoding(anyhow::anyhow!("internal worker failure")),
            Failure::Internal
        );
    }
}
