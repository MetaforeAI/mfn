use super::{CheckpointTxn, Metadata, Reader};
use crate::{state::Entry, PersistenceError, Result};
use lmdb::{Database, DatabaseFlags, Environment, EnvironmentFlags, Transaction, WriteFlags};
use mfn_core::v2::{ReceiptState, OPERATION_WINDOW_US};
use std::path::Path;

pub(super) struct Builder {
    env: Environment,
    canonical: Database,
    receipts: Database,
}

impl Builder {
    pub fn create(path: &Path, metadata: &Metadata) -> Result<Self> {
        let env = Environment::new()
            .set_max_dbs(3)
            .set_map_size(super::MAP_BYTES)
            .set_flags(EnvironmentFlags::NO_SUB_DIR | EnvironmentFlags::NO_SYNC)
            .open_with_permissions(path, 0o600)?;
        let canonical = env.create_db(Some("canonical"), DatabaseFlags::empty())?;
        let receipts = env.create_db(Some("receipts"), DatabaseFlags::empty())?;
        let meta = env.create_db(Some("metadata"), DatabaseFlags::empty())?;
        let mut txn = env.begin_rw_txn()?;
        txn.put(
            meta,
            &b"boundary",
            &serde_json::to_vec(metadata)?,
            WriteFlags::empty(),
        )?;
        txn.commit()?;
        Ok(Self {
            env,
            canonical,
            receipts,
        })
    }
}

impl Builder {
    pub(super) fn transaction(&self) -> Result<CheckpointTxn<'_>> {
        Ok(CheckpointTxn {
            txn: Some(self.env.begin_rw_txn()?),
            env: &self.env,
            canonical: self.canonical,
            rows: 0,
            bytes: 0,
            deadline: None,
        })
    }
}

impl Builder {
    pub fn copy(&self, previous: &Reader, cutoff: u64, deadline: std::time::Instant) -> Result<()> {
        self.copy_filtered(previous, cutoff, deadline, |_, _| Ok(true))
    }

    pub fn copy_filtered<K>(
        &self,
        previous: &Reader,
        cutoff: u64,
        deadline: std::time::Instant,
        mut keep: K,
    ) -> Result<()>
    where
        K: FnMut(&[u8], &[u8]) -> Result<bool>,
    {
        let mut batch = super::batches::Batches::new(self, deadline)?;
        previous.canonical(|key, value| {
            crate::state::check_deadline(deadline)?;
            if keep(key, value)? {
                batch.canonical(key, value)?;
            }
            Ok(())
        })?;
        previous.receipts(|_, value| {
            crate::state::check_deadline(deadline)?;
            let entry: Entry = serde_json::from_slice(value)?;
            batch.receipt(&entry, cutoff)
        })?;
        batch.finish()
    }

    pub fn finish(self) -> Result<()> {
        self.env.sync(true)?;
        drop(self);
        Ok(())
    }
}

impl Builder {
    pub(super) fn receipt(
        &self,
        txn: &mut CheckpointTxn<'_>,
        entry: &Entry,
        cutoff: u64,
    ) -> Result<()> {
        if entry.receipt.state != ReceiptState::Committed {
            return Err(PersistenceError::Corrupt(
                "checkpoint contains pending receipt",
            ));
        }
        let issued = entry.receipt.operation_id.issued_at_us()?;
        if issued.saturating_add(OPERATION_WINDOW_US) < cutoff {
            return Ok(());
        }
        let key = entry.receipt.operation_id.as_uuid().to_string();
        txn.put_database(
            self.receipts,
            key.as_bytes(),
            &serde_json::to_vec(entry)?,
            WriteFlags::NO_OVERWRITE,
        )?;
        Ok(())
    }
}
