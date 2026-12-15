use crate::{PersistenceError, Result};
use lmdb::{Cursor, Database, Environment, RwTransaction, Transaction, WriteFlags};

/// Bounded updates to a PRIVATE candidate, never the live canonical state.
/// Every actual write/deletion (including receipts) participates in chunking.
/// Chunk commits are safe: candidates are never opened before publication.
pub struct CheckpointTxn<'a> {
    pub(crate) txn: Option<RwTransaction<'a>>,
    pub(crate) env: &'a Environment,
    pub(crate) canonical: Database,
    pub(crate) rows: usize,
    pub(crate) bytes: usize,
    pub(crate) deadline: Option<std::time::Instant>,
}

impl CheckpointTxn<'_> {
    pub fn put(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        self.put_database(self.canonical, key, value, WriteFlags::empty())
    }
}

impl CheckpointTxn<'_> {
    pub fn get(&self, key: &[u8]) -> Result<Option<&[u8]>> {
        self.check_deadline()?;
        validate(key, &[])?;
        match self.read().get(self.canonical, &key) {
            Ok(value) => Ok(Some(value)),
            Err(lmdb::Error::NotFound) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

impl CheckpointTxn<'_> {
    pub fn delete(&mut self, key: &[u8]) -> Result<()> {
        self.check_deadline()?;
        validate(key, &[])?;
        let bytes = match self.read().get(self.canonical, &key) {
            Ok(value) => key.len() + value.len(),
            Err(lmdb::Error::NotFound) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        self.reserve(bytes)?;
        let db = self.canonical;
        self.write().del(db, &key, None)?;
        self.account(bytes)
    }
}

impl CheckpointTxn<'_> {
    /// Visit bounded canonical rows in lexicographic order without copying them.
    /// The callback must enforce its caller's deadline and cannot mutate this txn.
    pub fn visit_prefix<F>(&self, prefix: &[u8], mut visit: F) -> Result<()>
    where
        F: FnMut(&[u8], &[u8]) -> Result<()>,
    {
        validate(prefix, &[])?;
        let cursor = self.read().open_ro_cursor(self.canonical)?;
        let mut operation = lmdb_sys::MDB_SET_RANGE;
        loop {
            self.check_deadline()?;
            let input = (operation == lmdb_sys::MDB_SET_RANGE).then_some(prefix);
            let (key, value) = match cursor.get(input, None, operation) {
                Ok((key, value)) => (key.unwrap_or(prefix), value),
                Err(lmdb::Error::NotFound) => return Ok(()),
                Err(error) => return Err(error.into()),
            };
            if !key.starts_with(prefix) {
                return Ok(());
            }
            validate(key, value)?;
            visit(key, value)?;
            operation = lmdb_sys::MDB_NEXT;
        }
    }
}

impl CheckpointTxn<'_> {
    /// Delete only the matching sorted prefix strictly before an exact upper key.
    /// Later canonical rows remain intact; all deletions use actual chunk charges.
    pub fn delete_prefix_before(&mut self, prefix: &[u8], exclusive_end: &[u8]) -> Result<()> {
        validate(prefix, &[])?;
        validate(exclusive_end, &[])?;
        while let Some(key) = self.prefix_key(prefix)? {
            if key.as_slice() >= exclusive_end {
                break;
            }
            self.delete(&key)?;
        }
        Ok(())
    }
}

impl CheckpointTxn<'_> {
    pub fn delete_prefix(&mut self, prefix: &[u8]) -> Result<()> {
        validate(prefix, &[])?;
        while let Some(key) = self.prefix_key(prefix)? {
            self.delete(&key)?;
        }
        Ok(())
    }
}

impl CheckpointTxn<'_> {
    fn prefix_key(&self, prefix: &[u8]) -> Result<Option<Vec<u8>>> {
        self.check_deadline()?;
        let cursor = self.read().open_ro_cursor(self.canonical)?;
        let key = match cursor.get(Some(prefix), None, lmdb_sys::MDB_SET_RANGE) {
            Ok((key, _)) => key.unwrap_or(prefix),
            Err(lmdb::Error::NotFound) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if !key.starts_with(prefix) {
            return Ok(None);
        }
        validate(key, &[])?;
        Ok(Some(key.to_vec()))
    }
}

impl<'a> CheckpointTxn<'a> {
    fn read(&self) -> &RwTransaction<'a> {
        self.txn.as_ref().expect("open private transaction")
    }
}

impl<'a> CheckpointTxn<'a> {
    pub(super) fn write(&mut self) -> &mut RwTransaction<'a> {
        self.txn.as_mut().expect("open private transaction")
    }
}

impl<'a> CheckpointTxn<'a> {
    pub(super) fn put_database(
        &mut self,
        db: Database,
        key: &[u8],
        value: &[u8],
        flags: WriteFlags,
    ) -> Result<()> {
        validate(key, value)?;
        let bytes = key.len() + value.len();
        self.reserve(bytes)?;
        self.write().put(db, &key, &value, flags)?;
        self.account(bytes)
    }
}

impl<'a> CheckpointTxn<'a> {
    fn reserve(&mut self, bytes: usize) -> Result<()> {
        self.check_deadline()?;
        if self.rows != 0 && bytes > (1024_usize * 1024).saturating_sub(self.bytes) {
            self.roll()?;
        }
        Ok(())
    }
}

impl<'a> CheckpointTxn<'a> {
    fn account(&mut self, bytes: usize) -> Result<()> {
        self.rows += 1;
        self.bytes += bytes;
        if self.rows >= 128 || self.bytes >= 1024 * 1024 {
            self.roll()?;
        }
        Ok(())
    }
}

impl<'a> CheckpointTxn<'a> {
    fn roll(&mut self) -> Result<()> {
        self.check_deadline()?;
        self.txn
            .take()
            .expect("open private transaction")
            .commit()?;
        self.txn = Some(self.env.begin_rw_txn()?);
        self.rows = 0;
        self.bytes = 0;
        Ok(())
    }
}

impl<'a> CheckpointTxn<'a> {
    pub(super) fn commit(mut self) -> Result<()> {
        self.check_deadline()?;
        self.txn
            .take()
            .expect("open private transaction")
            .commit()?;
        Ok(())
    }
}

impl<'a> CheckpointTxn<'a> {
    fn check_deadline(&self) -> Result<()> {
        if let Some(deadline) = self.deadline {
            crate::state::check_deadline(deadline)?;
        }
        Ok(())
    }
}

pub(super) fn validate(key: &[u8], value: &[u8]) -> Result<()> {
    if key.is_empty() || key.len() > 511 || value.len() > super::MAX_VALUE {
        return Err(PersistenceError::Capacity);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
