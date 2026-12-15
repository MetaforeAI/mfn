//! Reconstruct only private committed state; descriptors pin source inodes.
use crate::{checkpoint::Restore, recovery, CommitBoundary, Journal, PersistenceError, Result};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReplayReport {
    pub events_replayed: usize,
    pub sequence: u64,
}

impl Journal {
    pub fn replay_committed<F>(
        &self,
        boundary: CommitBoundary,
        mut replay: F,
    ) -> Result<ReplayReport>
    where
        F: FnMut(&crate::Event) -> Result<()>,
    {
        self.reconstruct(boundary, |item| match item {
            Restore::Event(event) => replay(event),
            _ => Err(PersistenceError::Config(
                "checkpoint requires a canonical restorer",
            )),
        })
    }
}

impl Journal {
    /// Blocking I/O on private checkpoint+WAL sources, never live pending state.
    pub fn reconstruct<F>(&self, boundary: CommitBoundary, mut restore: F) -> Result<ReplayReport>
    where
        F: FnMut(Restore<'_>) -> Result<()>,
    {
        if boundary.store_generation != self.generation
            || boundary.sequence > self.committed_sequence()?
        {
            return Err(PersistenceError::Corrupt(
                "uncommitted or foreign replay boundary",
            ));
        }
        let mut view = {
            let catalog = self
                .catalog
                .lock()
                .map_err(|_| PersistenceError::Poisoned)?;
            crate::segments::View::open(&self.directory, catalog.clone())?
        };
        view.verify()?;
        if let Some(reader) = view.reader()? {
            if reader.metadata.boundary.sequence > boundary.sequence {
                return Err(PersistenceError::Corrupt(
                    "boundary predates retained checkpoint",
                ));
            }
            reader.canonical(|key, value| {
                restore(Restore::Canonical {
                    boundary: reader.metadata.boundary,
                    key,
                    value,
                })
            })?;
        }
        let report = recovery::replay_view(
            &mut view,
            Some(boundary.sequence),
            &self.shared.config,
            |event| restore(Restore::Event(event)),
        )?;
        Ok(ReplayReport {
            sequence: boundary.sequence,
            events_replayed: report.events,
        })
    }
}
