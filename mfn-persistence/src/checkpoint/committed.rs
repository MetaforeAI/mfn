//! Immutable, authenticated checkpoint-only views. Never read the active WAL.
use super::{Metadata, Reader};
use crate::{CommitBoundary, Journal, PersistenceError, Result, Snapshot};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};

/// A fully validated published checkpoint. Its FD/mapping outlive GC unlink.
/// A boundary covers checkpoint canonical rows only, never accepted/tail state.
pub struct CommittedSnapshot {
    reader: Reader,
    storage_failed: Arc<AtomicBool>,
}

impl CommittedSnapshot {
    pub fn boundary(&self) -> CommitBoundary {
        self.reader.metadata.boundary
    }

    /// Indexed lookup with caller-owned copy/clock bounds; no rescan or fsync.
    pub fn canonical_get_until(
        &self,
        key: &[u8],
        maximum_bytes: usize,
        deadline: Instant,
    ) -> Result<Option<Vec<u8>>> {
        crate::state::check_deadline(deadline)?;
        if self.storage_failed.load(Ordering::Acquire) {
            return Err(PersistenceError::WriterFailed);
        }
        let result = self.reader.get_until(key, maximum_bytes, deadline);
        if matches!(
            &result,
            Err(PersistenceError::Lmdb(_) | PersistenceError::Corrupt(_))
        ) {
            self.storage_failed.store(true, Ordering::Release);
            return result;
        }
        if self.storage_failed.load(Ordering::Acquire) {
            return Err(PersistenceError::WriterFailed);
        }
        result
    }
}

impl CommittedSnapshot {
    pub(crate) fn verified(
        reader: Reader,
        storage_failed: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<Arc<Self>> {
        validate(&reader, deadline)?;
        Ok(Arc::new(Self {
            reader,
            storage_failed,
        }))
    }

    pub(crate) fn reader(&self) -> &Reader {
        &self.reader
    }
}

impl Journal {
    /// O(1) metadata/Arc clone only. No file, transaction, hash or writer lock.
    /// Unrelated WAL failure does not revoke already immutable commitment.
    pub fn committed_snapshot(&self) -> Result<Option<Arc<CommittedSnapshot>>> {
        if self.storage_failed.load(Ordering::Acquire) {
            return Err(PersistenceError::WriterFailed);
        }
        let snapshot = self
            .committed
            .read()
            .map_err(|_| PersistenceError::Poisoned)?
            .clone();
        if self.storage_failed.load(Ordering::Acquire) {
            return Err(PersistenceError::WriterFailed);
        }
        Ok(snapshot)
    }
}

pub(super) fn prepare(
    directory: &Path,
    snapshot: &Snapshot,
    generation: uuid::Uuid,
    storage_failed: Arc<AtomicBool>,
    deadline: Instant,
) -> Result<Arc<CommittedSnapshot>> {
    crate::state::check_deadline(deadline)?;
    let mut source = crate::files::private_file(&directory.join(&snapshot.file.path), false)?;
    verify_file(&mut source, snapshot, deadline)?;
    let reader = Reader::open(source, snapshot, generation)?;
    CommittedSnapshot::verified(reader, storage_failed, deadline)
}

fn validate(reader: &Reader, deadline: Instant) -> Result<()> {
    reader.canonical(|_, _| crate::state::check_deadline(deadline))?;
    reader.receipts(|key, bytes| {
        crate::state::check_deadline(deadline)?;
        let entry: crate::state::Entry = serde_json::from_value(mfn_core::v2::strict_json(bytes)?)?;
        validate_receipt(key, &entry, &reader.metadata)
    })?;
    crate::state::check_deadline(deadline)
}

fn validate_receipt(key: &[u8], entry: &crate::state::Entry, metadata: &Metadata) -> Result<()> {
    let receipt = &entry.receipt;
    receipt.operation_id.issued_at_us()?;
    if key != receipt.operation_id.as_uuid().to_string().as_bytes()
        || receipt.store_generation != metadata.boundary.store_generation
        || receipt.sequence == 0
        || receipt.sequence > metadata.boundary.sequence
        || receipt.writer_epoch.is_nil()
        || receipt.state != mfn_core::v2::ReceiptState::Committed
    {
        return Err(PersistenceError::Corrupt("committed checkpoint receipt"));
    }
    Ok(())
}

fn verify_file(source: &mut File, snapshot: &Snapshot, deadline: Instant) -> Result<()> {
    use sha2::{Digest, Sha256};
    source.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0;
    loop {
        crate::state::check_deadline(deadline)?;
        let length = source.read(&mut buffer)?;
        if length == 0 {
            break;
        }
        hash.update(&buffer[..length]);
        bytes += length as u64;
    }
    if bytes != snapshot.file.bytes || <[u8; 32]>::from(hash.finalize()) != snapshot.file.sha256 {
        return Err(PersistenceError::Corrupt(
            "committed checkpoint file checksum",
        ));
    }
    source.seek(SeekFrom::Start(0))?;
    crate::state::check_deadline(deadline)
}

#[cfg(test)]
mod tests;

pub(super) fn verify_source(view: &mut crate::segments::View, failed: &AtomicBool) -> Result<()> {
    view.verify()
        .inspect_err(|_| failed.store(true, Ordering::Release))
}
