use super::{
    files, recovery,
    state::{Shared, State},
    worker, Event, JournalConfig, Recovery, Result,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::JoinHandle,
};
use tokio::sync::Notify;
use uuid::Uuid;

pub struct Journal {
    pub(crate) shared: Arc<Shared>,
    pub(crate) generation: Uuid,
    pub(crate) epoch: Uuid,
    pub(crate) worker: Option<JoinHandle<()>>,
    pub(crate) directory: PathBuf,
    pub(crate) disk: Arc<Mutex<super::segments::Disk>>,
    pub(crate) storage_failed: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) opened_at_us: u64,
    pub(crate) catalog: Arc<Mutex<super::Manifest>>,
    pub(crate) committed: std::sync::RwLock<Option<Arc<super::checkpoint::CommittedSnapshot>>>,
}

impl Journal {
    /// Replay into unpublished private state; no requests before this succeeds.
    pub fn open<F>(
        directory: &Path,
        config: JournalConfig,
        mut replay: F,
    ) -> Result<(Self, Recovery)>
    where
        F: FnMut(&Event) -> Result<()>,
    {
        Self::open_state(directory, config, |item| match item {
            super::checkpoint::Restore::Event(event) => replay(event),
            _ => Err(super::PersistenceError::Config(
                "checkpoint requires a canonical restorer",
            )),
        })
    }
}

impl Journal {
    #[cfg(test)]
    pub(crate) fn open_with_writer<F, W>(
        directory: &Path,
        config: JournalConfig,
        mut replay: F,
        writer: W,
    ) -> Result<(Self, Recovery)>
    where
        F: FnMut(&Event) -> Result<()>,
        W: FnOnce(files::Files, Arc<Shared>) + Send + 'static,
    {
        Self::open_state_with_writer(
            directory,
            config,
            |item| match item {
                super::checkpoint::Restore::Event(event) => replay(event),
                _ => Err(super::PersistenceError::Config(
                    "checkpoint requires a canonical restorer",
                )),
            },
            writer,
        )
    }
}

impl Journal {
    pub fn open_state<F>(
        directory: &Path,
        config: JournalConfig,
        restore: F,
    ) -> Result<(Self, Recovery)>
    where
        F: FnMut(super::checkpoint::Restore<'_>) -> Result<()>,
    {
        Self::open_state_with_writer(directory, config, restore, |files, shared| {
            worker::run(files, &shared)
        })
    }
}

impl Journal {
    fn open_state_with_writer<F, W>(
        directory: &Path,
        config: JournalConfig,
        restore: F,
        writer: W,
    ) -> Result<(Self, Recovery)>
    where
        F: FnMut(super::checkpoint::Restore<'_>) -> Result<()>,
        W: FnOnce(files::Files, Arc<Shared>) + Send + 'static,
    {
        config.validate()?;
        let mut files = files::open(directory, &config.owner)?;
        let mut recovered = recover_exclusive(&mut files, &config, restore)?;
        let committed = recovered.committed.take();
        let disk = Arc::clone(&files.disk);
        let (catalog, storage_failed) = {
            let storage = disk.lock().map_err(|_| super::PersistenceError::Poisoned)?;
            (Arc::clone(&storage.published), Arc::clone(&storage.failure))
        };
        let (shared, report) = shared_state(recovered, config)?;
        let generation = files.generation;
        let writer_shared = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name("mfn-journal".into())
            .spawn(move || writer(files, writer_shared))?;
        let journal = Self {
            shared,
            generation,
            epoch: Uuid::new_v4(),
            worker: Some(worker),
            directory: directory.to_path_buf(),
            opened_at_us: mfn_core::current_timestamp(),
            disk,
            catalog,
            storage_failed,
            committed: std::sync::RwLock::new(committed),
        };
        Ok((journal, report))
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.closing = true;
        }
        self.shared.notify();
    }
}

fn shared_state(
    recovered: recovery::Recovered,
    config: JournalConfig,
) -> Result<(Arc<Shared>, Recovery)> {
    let state = State {
        queue: Default::default(),
        ledger: recovered.ledger,
        expirations: recovered.expirations,
        bytes: 0,
        events: 0,
        next_sequence: recovered
            .report
            .committed_sequence
            .checked_add(1)
            .ok_or(super::PersistenceError::Capacity)?,
        committed_sequence: recovered.report.committed_sequence,
        closing: false,
        paused: false,
        failed: false,
        last_error: None,
        done: false,
    };
    let shared = Arc::new(Shared {
        committed: state.committed_sequence.into(),
        failed: false.into(),
        state: Mutex::new(state),
        wake: Default::default(),
        changed: Notify::new(),
        config,
    });
    Ok((shared, recovered.report))
}

// No other Arc or writer exists yet. Exclusive mutable access avoids holding a
// mutex across recovery hashing, LMDB transactions and caller restore callbacks.
fn recover_exclusive<F>(
    files: &mut files::Files,
    config: &JournalConfig,
    restore: F,
) -> Result<recovery::Recovered>
where
    F: FnMut(super::checkpoint::Restore<'_>) -> Result<()>,
{
    let disk = Arc::get_mut(&mut files.disk).ok_or(super::PersistenceError::Poisoned)?;
    let disk = disk
        .get_mut()
        .map_err(|_| super::PersistenceError::Poisoned)?;
    let recovered = recovery::recover(disk, config, restore)?;
    collect_leftovers(&disk.directory, &disk.manifest.body);
    Ok(recovered)
}

/// What killed writers left: marked checkpoint candidates, and the
/// temporaries of atomic writes in the store and under its pin directory.
/// A leftover that cannot be removed never keeps a store whose data
/// recovered from opening: it stays, is reported once per open by its file
/// name, and the next open tries again.
fn collect_leftovers(directory: &Path, body: &super::ManifestBody) {
    let pins = directory.join(super::checkpoint::PIN_DIRECTORY);
    let failures = super::checkpoint::collect_candidates(directory, body)
        .into_iter()
        .chain(super::manifest::io::collect_temporaries(directory, ""))
        .chain(super::manifest::io::collect_temporaries(&pins, "pins/"));
    for failure in failures {
        // This library has no logger dependency; a file name, never a path.
        eprintln!("MFN: a leftover of a killed write was not removed at open: {failure}");
    }
}
