//! Explicit job-lock release: close-on-exec does not cover fork-to-exec inheritance.
use crate::{files, PersistenceError, Result};
use std::{fs::File, path::Path};

pub(super) struct JobLock(Option<File>);

impl JobLock {
    pub(super) fn acquire(engine_root: &Path) -> Result<Self> {
        files::private_directory(engine_root)?;
        let path = engine_root.join("snapshot.lock");
        let file = files::private_file(&path, !path.try_exists()?)?;
        file.try_lock()
            .map_err(|_| PersistenceError::SnapshotBusy)?;
        Ok(Self(Some(file)))
    }

    pub(super) fn finish<T>(mut self, result: Result<T>) -> Result<T> {
        // Checkpoint work has finished before releasing exclusive ownership.
        // Report release failure even when publication has already committed.
        self.0.take().expect("owned checkpoint lock").unlock()?;
        result
    }
}

impl Drop for JobLock {
    fn drop(&mut self) {
        // Unwinding must also release the inherited open-file-description lock.
        // Normal completion uses finish(), which reports unlock failures.
        if let Some(file) = self.0.take() {
            let _ = file.unlock();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn retained(result: Result<()>) -> Result<()> {
        let root = crate::tests::tempdir();
        let lock = JobLock::acquire(root.path()).unwrap();
        let inherited = lock.0.as_ref().unwrap().try_clone().unwrap();
        assert!(matches!(
            JobLock::acquire(root.path()),
            Err(PersistenceError::SnapshotBusy)
        ));
        let outcome = lock.finish(result);
        let next = JobLock::acquire(root.path()).expect("completed job releases inherited lock");
        drop(inherited);
        next.finish(Ok(())).unwrap();
        outcome
    }

    #[test]
    fn successful_job_releases_inherited_descriptor() {
        retained(Ok(())).unwrap();
    }

    #[test]
    fn failed_job_releases_inherited_descriptor_without_hiding_failure() {
        assert!(matches!(
            retained(Err(PersistenceError::Deadline)),
            Err(PersistenceError::Deadline)
        ));
    }

    #[test]
    fn unwinding_releases_inherited_descriptor() {
        let root = crate::tests::tempdir();
        let lock = JobLock::acquire(root.path()).unwrap();
        let inherited = lock.0.as_ref().unwrap().try_clone().unwrap();
        let result = std::panic::catch_unwind(move || {
            let _owned = lock;
            panic!("fixture checkpoint failure");
        });
        assert!(result.is_err());
        JobLock::acquire(root.path())
            .unwrap()
            .finish(Ok(()))
            .unwrap();
        drop(inherited);
    }
}
