//! Candidate batches count actual canonical/receipt writes inside CheckpointTxn.
use super::{builder::Builder, CheckpointTxn};
use crate::{Event, Result};

pub(super) struct Batches<'a> {
    builder: &'a Builder,
    transaction: Option<CheckpointTxn<'a>>,
}

impl<'a> Batches<'a> {
    pub fn new(builder: &'a Builder, deadline: std::time::Instant) -> Result<Self> {
        let mut transaction = builder.transaction()?;
        transaction.deadline = Some(deadline);
        Ok(Self {
            builder,
            transaction: Some(transaction),
        })
    }

    pub fn canonical(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        self.transaction
            .as_mut()
            .expect("open candidate transaction")
            .put(key, value)
    }

    pub fn receipt(&mut self, entry: &crate::state::Entry, cutoff: u64) -> Result<()> {
        self.builder.receipt(
            self.transaction
                .as_mut()
                .expect("open candidate transaction"),
            entry,
            cutoff,
        )
    }
}

impl Batches<'_> {
    pub fn effect<F>(&mut self, event: &Event, cutoff: u64, apply: &mut F) -> Result<()>
    where
        F: FnMut(&mut CheckpointTxn<'_>, &Event) -> Result<()>,
    {
        apply(
            self.transaction
                .as_mut()
                .expect("open candidate transaction"),
            event,
        )?;
        let entry = crate::state::Entry {
            receipt: event.receipt.clone(),
            hash: event.intent_hash,
        };
        self.receipt(&entry, cutoff)
    }

    pub fn finish(mut self) -> Result<()> {
        self.transaction
            .take()
            .expect("open candidate transaction")
            .commit()
    }
}
