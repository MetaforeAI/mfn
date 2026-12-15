use crate::{Journal, PersistenceError, Result};
use std::sync::TryLockError;

impl Journal {
    /// The caller runs a bounded scheduler outside request and canonical locks.
    /// A busy writer is retried next tick rather than blocking the async runtime.
    pub fn checkpoint_due(&self, now_us: u64) -> Result<bool> {
        let disk = match self.disk.try_lock() {
            Ok(disk) => disk,
            Err(TryLockError::WouldBlock) => return Ok(false),
            Err(_) => return Err(PersistenceError::Poisoned),
        };
        let captured_at = disk
            .manifest
            .body
            .snapshot
            .as_ref()
            .map_or(self.opened_at_us, |snapshot| snapshot.created_at_us);
        let sealed_bytes: u64 = disk
            .manifest
            .body
            .sealed_segments
            .iter()
            .map(|s| s.file.bytes.saturating_sub(24))
            .sum();
        let unsnapshotted =
            sealed_bytes.saturating_add(disk.wal.metadata()?.len().saturating_sub(24));
        Ok(due(captured_at, now_us, unsnapshotted))
    }
}

fn due(captured_at: u64, now_us: u64, unsnapshotted: u64) -> bool {
    unsnapshotted > 0
        && (now_us.saturating_sub(captured_at) >= 300_000_000 || unsnapshotted >= 256 * 1024 * 1024)
}

#[cfg(test)]
mod tests {
    #[test]
    fn first_of_five_minutes_or_256_mib_triggers_without_clock_underflow() {
        assert!(!super::due(100, 300_000_099, 256 * 1024 * 1024 - 1));
        assert!(!super::due(100, 300_000_100, 0));
        assert!(super::due(100, 300_000_100, 1));
        assert!(super::due(100, 100, 256 * 1024 * 1024));
        assert!(!super::due(100, 99, 0));
        assert!(!super::due(100, 99, 1));
    }
}
