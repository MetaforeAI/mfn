use super::Metadata;
use crate::{CommitBoundary, PersistenceError, Result, Snapshot};
use lmdb::{Cursor, Database, Environment, EnvironmentFlags, Transaction};
use std::{fs::File, os::fd::AsRawFd};

pub(crate) struct Reader {
    env: Environment,
    pub metadata: Metadata,
    canonical: Database,
    receipts: Database,
    // Keep the exact verified descriptor alive, independent of directory GC.
    _source: File,
    #[cfg(test)]
    scans: std::sync::atomic::AtomicUsize,
}

impl Reader {
    pub fn open(source: File, snapshot: &Snapshot, generation: uuid::Uuid) -> Result<Self> {
        let path = std::path::PathBuf::from(format!("/proc/self/fd/{}", source.as_raw_fd()));
        let env = Environment::new()
            .set_max_dbs(3)
            .set_flags(
                EnvironmentFlags::READ_ONLY
                    | EnvironmentFlags::NO_SUB_DIR
                    | EnvironmentFlags::NO_LOCK,
            )
            .open_with_permissions(&path, 0o600)?;
        let canonical = env.open_db(Some("canonical"))?;
        let receipts = env.open_db(Some("receipts"))?;
        let db = env.open_db(Some("metadata"))?;
        let txn = env.begin_ro_txn()?;
        let metadata: Metadata = mfn_core::v2::strict_json(txn.get(db, &b"boundary")?)?;
        let expected = CommitBoundary {
            store_generation: generation,
            sequence: snapshot.covered_sequence,
        };
        if metadata.boundary != expected || metadata.receipt_cutoff_us != snapshot.receipt_cutoff_us
        {
            return Err(PersistenceError::Corrupt("checkpoint metadata/boundary"));
        }
        drop(txn);
        Ok(Self {
            env,
            metadata,
            canonical,
            receipts,
            _source: source,
            #[cfg(test)]
            scans: std::sync::atomic::AtomicUsize::new(0),
        })
    }
}

impl Reader {
    pub fn canonical<F>(&self, callback: F) -> Result<()>
    where
        F: FnMut(&[u8], &[u8]) -> Result<()>,
    {
        self.rows(self.canonical, callback)
    }

    pub fn receipts<F>(&self, callback: F) -> Result<()>
    where
        F: FnMut(&[u8], &[u8]) -> Result<()>,
    {
        self.rows(self.receipts, callback)
    }
}

impl Reader {
    fn rows<F>(&self, db: Database, mut callback: F) -> Result<()>
    where
        F: FnMut(&[u8], &[u8]) -> Result<()>,
    {
        let txn = self.env.begin_ro_txn()?;
        let cursor = txn.open_ro_cursor(db)?;
        #[cfg(test)]
        self.scans
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // The crate's iterators silently end on any LMDB cursor error. Use
        // fallible cursor operations, including empty DBs, to fail closed.
        let mut next = cursor.get(None, None, lmdb_sys::MDB_FIRST);
        loop {
            let (key, value) = match next {
                Ok((Some(key), value)) => (key, value),
                Err(lmdb::Error::NotFound) => break,
                Err(error) => return Err(error.into()),
                _ => return Err(PersistenceError::Corrupt("checkpoint cursor key")),
            };
            if key.is_empty() || key.len() > 511 || value.len() > super::MAX_VALUE {
                return Err(PersistenceError::Corrupt("checkpoint row bound"));
            }
            callback(key, value)?;
            next = cursor.get(None, None, lmdb_sys::MDB_NEXT);
        }
        Ok(())
    }
}

impl Reader {
    pub(super) fn get_until(
        &self,
        key: &[u8],
        maximum: usize,
        deadline: std::time::Instant,
    ) -> Result<Option<Vec<u8>>> {
        crate::state::check_deadline(deadline)?;
        if key.is_empty() || key.len() > 511 || maximum > super::MAX_VALUE {
            return Err(PersistenceError::Capacity);
        }
        let txn = self.env.begin_ro_txn()?;
        let value = match txn.get(self.canonical, &key) {
            Ok(value) => value,
            Err(lmdb::Error::NotFound) => {
                crate::state::check_deadline(deadline)?;
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        crate::state::check_deadline(deadline)?;
        if value.len() > super::MAX_VALUE {
            return Err(PersistenceError::Corrupt("committed checkpoint row bound"));
        }
        if value.len() > maximum {
            return Err(PersistenceError::Capacity);
        }
        let mut output = Vec::new();
        output
            .try_reserve_exact(value.len())
            .map_err(|_| PersistenceError::Capacity)?;
        for chunk in value.chunks(64 * 1024) {
            crate::state::check_deadline(deadline)?;
            output.extend_from_slice(chunk);
        }
        crate::state::check_deadline(deadline)?;
        Ok(Some(output))
    }
}

#[cfg(test)]
impl Reader {
    pub(super) fn scan_count(&self) -> usize {
        self.scans.load(std::sync::atomic::Ordering::Relaxed)
    }
}
