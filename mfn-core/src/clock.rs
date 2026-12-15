use std::time::{SystemTime, UNIX_EPOCH};

/// Current UTC microseconds, matching the original clock's pre-epoch zero floor.
#[must_use]
pub fn current_timestamp() -> u64 {
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    u64::try_from(micros).unwrap_or(u64::MAX)
}
