use super::{builder::Builder, job_lock::JobLock, CheckpointTxn, Metadata};
use crate::{
    files, manifest, recovery, state::check_deadline, CommitBoundary, Event, Journal, Manifest,
    PersistenceError, Result, Snapshot,
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

impl Journal {
    pub fn checkpoint<F>(&self, engine_root: &Path, apply: F) -> Result<Manifest>
    where
        F: FnMut(&mut CheckpointTxn<'_>, &Event) -> Result<()>,
    {
        self.checkpoint_filtered(engine_root, |_, _| Ok(true), apply)
    }

    pub fn checkpoint_filtered<K, F>(
        &self,
        engine_root: &Path,
        keep: K,
        apply: F,
    ) -> Result<Manifest>
    where
        K: FnMut(&[u8], &[u8]) -> Result<bool>,
        F: FnMut(&mut CheckpointTxn<'_>, &Event) -> Result<()>,
    {
        self.checkpoint_filtered_until(
            engine_root,
            Instant::now() + Duration::from_secs(300),
            keep,
            apply,
        )
    }
}

impl Journal {
    /// Blocking reconstruction under ONE explicit engine-wide job lock. Only
    /// immutable checkpoint+committed WAL is read, never pending hot state.
    pub fn checkpoint_until<F>(
        &self,
        engine_root: &Path,
        deadline: Instant,
        apply: F,
    ) -> Result<Manifest>
    where
        F: FnMut(&mut CheckpointTxn<'_>, &Event) -> Result<()>,
    {
        check_deadline(deadline)?;
        let job = JobLock::acquire(engine_root)?;
        type KeepAll = fn(&[u8], &[u8]) -> Result<bool>;
        let none: Option<KeepAll> = None;
        job.finish(self.checkpoint_locked(deadline, none, apply))
    }

    /// Blocking reconstruction with a keep-filter over previous canonical rows.
    /// Dropped keys never enter the candidate checkpoint; `apply` still runs on
    /// post-checkpoint WAL events.
    pub fn checkpoint_filtered_until<K, F>(
        &self,
        engine_root: &Path,
        deadline: Instant,
        keep: K,
        apply: F,
    ) -> Result<Manifest>
    where
        K: FnMut(&[u8], &[u8]) -> Result<bool>,
        F: FnMut(&mut CheckpointTxn<'_>, &Event) -> Result<()>,
    {
        check_deadline(deadline)?;
        let job = JobLock::acquire(engine_root)?;
        job.finish(self.checkpoint_locked(deadline, Some(keep), apply))
    }
}

impl Journal {
    /// Alias for filtered checkpoint publication.
    pub fn publish_filtered<K, F>(
        &self,
        engine_root: &Path,
        deadline: Instant,
        keep: K,
        apply: F,
    ) -> Result<Manifest>
    where
        K: FnMut(&[u8], &[u8]) -> Result<bool>,
        F: FnMut(&mut CheckpointTxn<'_>, &Event) -> Result<()>,
    {
        self.checkpoint_filtered_until(engine_root, deadline, keep, apply)
    }

    fn checkpoint_locked<K, F>(
        &self,
        deadline: Instant,
        keep: Option<K>,
        apply: F,
    ) -> Result<Manifest>
    where
        K: FnMut(&[u8], &[u8]) -> Result<bool>,
        F: FnMut(&mut CheckpointTxn<'_>, &Event) -> Result<()>,
    {
        {
            let state = self.shared.lock_until(deadline)?;
            if state.failed || state.closing {
                return Err(PersistenceError::WriterFailed);
            }
        }
        let (view, boundary) = self.capture(deadline)?;
        let snapshot = self.build_checkpoint(view, boundary, deadline, keep, apply)?;
        let prepared = super::committed::prepare(
            &self.directory,
            &snapshot,
            self.generation,
            std::sync::Arc::clone(&self.storage_failed),
            deadline,
        );
        let result =
            prepared.and_then(|view| self.publish_checkpoint(snapshot.clone(), view, deadline));
        self.settle_candidate(&snapshot, result)
    }
}

impl Journal {
    /// A published candidate loses its marker; an unpublished one is removed
    /// unless storage failed (then the next open collects it by its marker).
    fn settle_candidate(&self, snapshot: &Snapshot, result: Result<Manifest>) -> Result<Manifest> {
        if result.is_ok() {
            if super::candidate::settle(&self.directory, &snapshot.file.path).is_err() {
                // Published; the marker that remains is settled by the next open.
                eprintln!("MFN: published checkpoint marker cleanup failed; inspect storage");
            }
        } else if !self
            .storage_failed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            self.discard_unpublished(snapshot)?;
        }
        result
    }
}

impl Journal {
    fn capture(&self, deadline: Instant) -> Result<(crate::segments::View, CommitBoundary)> {
        let mut disk = crate::state::lock_until(&self.disk, deadline)?;
        if disk.failed {
            return Err(PersistenceError::WriterFailed);
        }
        disk.seal()?;
        let boundary = CommitBoundary {
            store_generation: self.generation,
            sequence: disk.sequence,
        };
        Ok((disk.view()?, boundary))
    }
}

impl Journal {
    fn build_checkpoint<K, F>(
        &self,
        mut view: crate::segments::View,
        boundary: CommitBoundary,
        deadline: Instant,
        keep: Option<K>,
        mut apply: F,
    ) -> Result<Snapshot>
    where
        K: FnMut(&[u8], &[u8]) -> Result<bool>,
        F: FnMut(&mut CheckpointTxn<'_>, &Event) -> Result<()>,
    {
        super::committed::verify_source(&mut view, &self.storage_failed)?;
        check_deadline(deadline)?;
        let id = uuid::Uuid::new_v4();
        let name = format!("checkpoint-{id}.mdb");
        let cutoff = mfn_core::current_timestamp();
        let metadata = Metadata {
            boundary,
            receipt_cutoff_us: cutoff,
        };
        let candidate = super::candidate::Candidate::create(&self.directory, &name)?;
        let builder = Builder::create(&self.directory.join(&name), &metadata)?;
        copy_previous(&builder, &view, cutoff, deadline, keep)?;
        let mut batch = super::batches::Batches::new(&builder, deadline)?;
        recovery::replay_view(
            &mut view,
            Some(boundary.sequence),
            &self.shared.config,
            |event| {
                check_deadline(deadline)?;
                batch.effect(event, cutoff, &mut apply)
            },
        )?;
        batch.finish()?;
        builder.finish()?;
        remove_lmdb_lock(&self.directory, &name)?;
        manifest::sync_directory(&self.directory)?;
        let file = manifest::digest_file(&self.directory, &name)?;
        candidate.retain();
        Ok(Snapshot {
            checkpoint_id: id,
            created_at_us: cutoff,
            covered_sequence: boundary.sequence,
            receipt_cutoff_us: cutoff,
            file,
        })
    }
}

fn copy_previous<K>(
    builder: &Builder,
    view: &crate::segments::View,
    cutoff: u64,
    deadline: Instant,
    keep: Option<K>,
) -> Result<()>
where
    K: FnMut(&[u8], &[u8]) -> Result<bool>,
{
    let Some(previous) = view.reader()? else {
        return Ok(());
    };
    match keep {
        Some(filter) => builder.copy_filtered(&previous, cutoff, deadline, filter),
        None => builder.copy(&previous, cutoff, deadline),
    }
}

impl Journal {
    fn publish_checkpoint(
        &self,
        snapshot: Snapshot,
        committed: std::sync::Arc<super::CommittedSnapshot>,
        deadline: Instant,
    ) -> Result<Manifest> {
        let mut disk = crate::state::lock_until(&self.disk, deadline)?;
        let mut body = disk.manifest.body.clone();
        if body
            .snapshot
            .as_ref()
            .is_some_and(|old| old.covered_sequence > snapshot.covered_sequence)
        {
            return Err(PersistenceError::Corrupt(
                "checkpoint publication regressed",
            ));
        }
        if let Some(previous) = body.snapshot.take() {
            body.retired_files.push(previous.file);
        }
        let segments = std::mem::take(&mut body.sealed_segments);
        for segment in segments {
            if segment.ending_sequence <= snapshot.covered_sequence {
                body.retired_files.push(segment.file);
            } else {
                body.sealed_segments.push(segment);
            }
        }
        body.snapshot = Some(snapshot);
        let next = Manifest::new(body)?;
        check_deadline(deadline)?;
        disk.install(next)?;
        let retired = self.install_committed(&committed)?;
        let result = super::leases::collect(&mut disk).map(|()| disk.manifest.clone());
        drop(disk);
        drop(retired); // Last-reader unmap/close is never under writer/catalog/cache guards.
        result
    }
}

fn remove_lmdb_lock(directory: &Path, name: &str) -> Result<()> {
    // The private builder is closed, and no published reader uses locking.
    // Delete exactly its owned lock file, never enumerate arbitrary paths.
    let path = directory.join(format!("{name}-lock"));
    drop(files::private_file(&path, false)?);
    std::fs::remove_file(path)?;
    Ok(())
}

impl Journal {
    fn discard_unpublished(&self, snapshot: &Snapshot) -> Result<()> {
        let published = {
            let catalog = self
                .catalog
                .lock()
                .map_err(|_| PersistenceError::Poisoned)?;
            catalog
                .body
                .snapshot
                .as_ref()
                .is_some_and(|s| s.checkpoint_id == snapshot.checkpoint_id)
        };
        if !published {
            super::candidate::discard(&self.directory, &snapshot.file.path)?;
        }
        Ok(())
    }
}

impl Journal {
    fn install_committed(
        &self,
        committed: &std::sync::Arc<super::CommittedSnapshot>,
    ) -> Result<Option<std::sync::Arc<super::CommittedSnapshot>>> {
        let mut current = self.committed.write().map_err(|_| {
            self.storage_failed
                .store(true, std::sync::atomic::Ordering::Release);
            PersistenceError::Poisoned
        })?;
        Ok(current.replace(std::sync::Arc::clone(committed)))
    }
}
