mod admission;
pub(crate) mod checkpoint;
mod checkpoint_kill;
mod cleanup_failure;
mod concurrency;
mod control;
mod crash;
mod deadlines;
mod faults;
mod frame_bounds;
mod identity;
mod inherited_lock;
mod kill_rounds;
mod recovery;
mod replay;
mod source_failure;
mod temporaries;

use super::{Journal, JournalConfig};
use serde_json::json;
use std::{path::Path, time::Duration};

pub(crate) fn tempdir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    directory
}

fn open(path: &Path) -> Journal {
    Journal::open(path, JournalConfig::default(), |_| Ok(()))
        .unwrap()
        .0
}

fn submit(journal: &Journal, key: &str) -> mfn_core::v2::Receipt {
    let value = json!({"key": key, "vector": [3.0, 4.0], "metadata": {"tag": "retained"}});
    journal
        .admit(
            mfn_core::v2::OperationId::new(),
            &value,
            value.clone(),
            |_| {},
        )
        .unwrap()
}

fn stop(journal: &mut Journal) {
    journal.shutdown(Duration::from_secs(5)).unwrap();
}

// fork/exec temporarily inherits other threads' flock descriptors, even with
// CLOEXEC. Isolate OS-process crash tests from unrelated stores; concurrency
// within a store is still exercised by eight simultaneous admission threads.
static ISOLATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn serial() -> tokio::sync::MutexGuard<'static, ()> {
    ISOLATION.blocking_lock()
}

async fn serial_async() -> tokio::sync::MutexGuard<'static, ()> {
    ISOLATION.lock().await
}
