//! A build's candidate is named by a durable marker before the candidate file
//! exists. An ordinary failure removes this job's files and marker; an abrupt
//! exit bypasses Drop and leaves them, and the next open removes exactly the
//! candidates its markers name that the manifest neither publishes nor retires.
//! A file without a marker is never deleted: absence from the manifest alone is
//! not permission to delete. Unreferenced crash candidates are never replayed.
use crate::{files, manifest, ManifestBody, Result};
use std::path::{Path, PathBuf};

const PREFIX: &str = "checkpoint-";
const SUFFIX: &str = ".mdb";
const MARKER: &str = ".candidate";

pub(super) struct Candidate {
    directory: PathBuf,
    name: String,
    retained: bool,
}

impl Candidate {
    pub fn create(directory: &Path, name: &str) -> Result<Self> {
        if directory.join(format!("{name}-lock")).try_exists()? {
            return Err(crate::PersistenceError::Config(
                "checkpoint lock filename collision",
            ));
        }
        let marker = directory.join(format!("{name}{MARKER}"));
        drop(files::private_file(&marker, true)?);
        manifest::sync_directory(directory)?;
        // Establish exclusive ownership BEFORE constructing a cleanup guard.
        // A create_new collision must never delete somebody else's file.
        if let Err(error) = files::private_file(&directory.join(name), true) {
            std::fs::remove_file(&marker)?;
            return Err(error);
        }
        Ok(Self {
            directory: directory.to_owned(),
            name: name.to_owned(),
            retained: false,
        })
    }

    pub fn retain(mut self) {
        self.retained = true;
    }
}

impl Drop for Candidate {
    fn drop(&mut self) {
        if !self.retained && discard(&self.directory, &self.name).is_err() {
            // This library has no logger dependency or memory/path labels. The
            // job already returns failure; surface cleanup failure as well.
            eprintln!("MFN: unpublished checkpoint cleanup failed; inspect storage");
        }
    }
}

/// Removes an unpublished candidate, its LMDB lock file and its marker.
pub(super) fn discard(directory: &Path, name: &str) -> Result<()> {
    remove(&[
        directory.join(name),
        directory.join(format!("{name}-lock")),
        directory.join(format!("{name}{MARKER}")),
    ])?;
    manifest::sync_directory(directory)
}

/// After publication: the candidate is the manifest's; only its marker goes.
pub(super) fn settle(directory: &Path, name: &str) -> Result<()> {
    remove(&[directory.join(format!("{name}{MARKER}"))])?;
    manifest::sync_directory(directory)
}

fn remove(paths: &[PathBuf]) -> Result<()> {
    for path in paths {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// At open, under the writer lock: every marked candidate a killed build left.
/// A candidate the manifest publishes or retires keeps its file (publication
/// finished; retirement collects it) and loses its marker. A candidate that
/// cannot be cleaned keeps its marker and is answered as `<name>: <error>`,
/// so that the next open tries again.
pub(crate) fn collect(directory: &Path, body: &ManifestBody) -> Vec<String> {
    let names = match marked(directory) {
        Ok(names) => names,
        Err(error) => return vec![format!("candidate markers: {error}")],
    };
    let clean = |name: &String| {
        let published = body
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.file.path == *name);
        let retired = body.retired_files.iter().any(|file| file.path == *name);
        if published || retired {
            settle(directory, name)
        } else {
            discard(directory, name)
        }
    };
    names
        .iter()
        .filter_map(|name| clean(name).err().map(|error| format!("{name}: {error}")))
        .collect()
}

/// Candidate names (`checkpoint-<UUID>.mdb`) that have a marker.
fn marked(directory: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let file = entry?.file_name();
        let Some(name) = file.to_str().and_then(|file| file.strip_suffix(MARKER)) else {
            continue;
        };
        let id = name
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.strip_suffix(SUFFIX));
        if id.is_some_and(|id| uuid::Uuid::try_parse(id).is_ok()) {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}
