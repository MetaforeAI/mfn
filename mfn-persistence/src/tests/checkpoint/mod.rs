mod async_locks;
mod concurrency;
mod deadlines;
mod failures;
mod filtered;
mod leases;
pub(crate) mod publication;
mod recovery;
mod segments;

use crate::{
    checkpoint::{CheckpointTxn, Restore},
    Event, Journal, JournalConfig, Result,
};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

type Rows = BTreeMap<String, Value>;

fn apply(txn: &mut CheckpointTxn<'_>, event: &Event) -> Result<()> {
    let key = event.payload["key"].as_str().unwrap().as_bytes();
    if event.payload["deleted"] == true {
        return txn.delete(key);
    }
    txn.put(key, &serde_json::to_vec(&event.payload)?)
}

fn open(path: &Path) -> (Journal, Rows, crate::Recovery) {
    let mut rows = BTreeMap::new();
    let (journal, report) = Journal::open_state(path, JournalConfig::default(), |item| {
        match item {
            Restore::Canonical { key, value, .. } => {
                rows.insert(
                    std::str::from_utf8(key).unwrap().to_owned(),
                    serde_json::from_slice(value)?,
                );
            }
            Restore::Event(event) => {
                let key = event.payload["key"].as_str().unwrap().to_owned();
                if event.payload["deleted"] == true {
                    rows.remove(&key);
                } else {
                    rows.insert(key, event.payload.clone());
                }
            }
        }
        Ok(())
    })
    .unwrap();
    (journal, rows, report)
}

fn checkpoint(journal: &Journal, root: &Path) -> crate::Manifest {
    journal.checkpoint(root, apply).unwrap()
}
