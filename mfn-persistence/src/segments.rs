//! Active WAL ownership and atomic sealed segment catalog transitions.
use crate::{files, manifest, Manifest, ManifestBody, PersistenceError, Result, Segment};
use std::{
    fs::File,
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

pub(crate) const ROTATE_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) struct Disk {
    pub wal: File,
    pub manifest: Manifest,
    pub directory: PathBuf,
    pub sequence: u64,
    pub published: Arc<Mutex<Manifest>>,
    pub failed: bool,
    pub failure: Arc<std::sync::atomic::AtomicBool>,
}

pub(crate) struct View {
    pub manifest: Manifest,
    pub files: Vec<File>,
    pub snapshot: Option<File>,
}

pub(crate) fn open(
    directory: &Path,
    mut wal: File,
    generation: Uuid,
    fresh: bool,
    owner: &str,
) -> Result<Disk> {
    let manifest = if fresh {
        let root = Manifest::new(ManifestBody {
            version: 2,
            intent_encoding: "MFN-CI2".into(),
            owner: owner.into(),
            store_generation: generation,
            snapshot: None,
            sealed_segments: vec![],
            active_path: "journal.v2".into(),
            active_starting_sequence: 1,
            retired_files: vec![],
        })?;
        manifest::publish(directory, &root)?;
        root
    } else {
        manifest::load(directory)?
    };
    if manifest.body.store_generation != generation || manifest.body.owner != owner {
        return Err(PersistenceError::Corrupt("root/store generation mismatch"));
    }
    if manifest.body.active_path != "journal.v2" {
        wal = files::private_file(&directory.join(&manifest.body.active_path), false)?;
        if files::read_header(&mut wal)? != generation {
            return Err(PersistenceError::Corrupt("active generation mismatch"));
        }
    }
    Ok(Disk {
        wal,
        directory: directory.to_owned(),
        sequence: 0,
        published: Arc::new(Mutex::new(manifest.clone())),
        failed: false,
        failure: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        manifest,
    })
}

impl Disk {
    pub fn seal(&mut self) -> Result<()> {
        if self.sequence < self.manifest.body.active_starting_sequence {
            return Ok(());
        }
        self.wal.sync_all()?;
        let mut body = self.manifest.body.clone();
        let file = manifest::digest_file(&self.directory, &body.active_path)?;
        body.sealed_segments.push(Segment {
            file,
            starting_sequence: body.active_starting_sequence,
            ending_sequence: self.sequence,
        });
        body.active_starting_sequence = self
            .sequence
            .checked_add(1)
            .ok_or(PersistenceError::Capacity)?;
        body.active_path = format!("wal-{}.v2", Uuid::new_v4());
        let mut next = files::private_file(&self.directory.join(&body.active_path), true)?;
        next.write_all(crate::frame::MAGIC)?;
        next.write_all(body.store_generation.as_bytes())?;
        next.sync_all()?;
        let next_root = Manifest::new(body)?;
        self.install(next_root)?;
        self.wal = next;
        Ok(())
    }
}

impl Disk {
    pub fn view(&self) -> Result<View> {
        View::open(&self.directory, self.manifest.clone())
    }

    pub fn install(&mut self, next: Manifest) -> Result<()> {
        let mut published = self
            .published
            .lock()
            .map_err(|_| PersistenceError::Poisoned)?;
        if self.failed {
            return Err(PersistenceError::WriterFailed);
        }
        if let Err(error) = manifest::publish(&self.directory, &next) {
            self.failed = true;
            self.failure
                .store(true, std::sync::atomic::Ordering::Release);
            return Err(error);
        }
        *published = next.clone();
        self.manifest = next;
        Ok(())
    }
}

impl View {
    pub fn open(directory: &Path, manifest: Manifest) -> Result<Self> {
        let mut files = Vec::new();
        for segment in &manifest.body.sealed_segments {
            files.push(crate::files::private_file(
                &directory.join(&segment.file.path),
                false,
            )?);
        }
        let snapshot = manifest
            .body
            .snapshot
            .as_ref()
            .map(|s| crate::files::private_file(&directory.join(&s.file.path), false))
            .transpose()?;
        files.push(crate::files::private_file(
            &directory.join(&manifest.body.active_path),
            false,
        )?);
        Ok(Self {
            manifest,
            files,
            snapshot,
        })
    }
}

impl View {
    pub fn verify(&mut self) -> Result<()> {
        for (file, segment) in self
            .files
            .iter_mut()
            .zip(&self.manifest.body.sealed_segments)
        {
            verify_descriptor(file, &segment.file)?;
        }
        if let (Some(file), Some(snapshot)) = (&mut self.snapshot, &self.manifest.body.snapshot) {
            verify_descriptor(file, &snapshot.file)?;
        }
        Ok(())
    }

    pub fn reader(&self) -> Result<Option<crate::checkpoint::Reader>> {
        match (&self.snapshot, &self.manifest.body.snapshot) {
            (Some(file), Some(snapshot)) => Ok(Some(crate::checkpoint::Reader::open(
                file.try_clone()?,
                snapshot,
                self.manifest.body.store_generation,
            )?)),
            (None, None) => Ok(None),
            _ => Err(PersistenceError::Corrupt("missing checkpoint descriptor")),
        }
    }
}

fn verify_descriptor(file: &mut File, expected: &crate::SnapshotFile) -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    file.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0;
    loop {
        let length = file.read(&mut buffer)?;
        if length == 0 {
            break;
        }
        hash.update(&buffer[..length]);
        bytes += length as u64;
    }
    let digest: [u8; 32] = hash.finalize().into();
    if bytes != expected.bytes || digest != expected.sha256 {
        return Err(PersistenceError::Corrupt("immutable file checksum"));
    }
    file.seek(SeekFrom::Start(0))?;
    Ok(())
}

pub(crate) fn position_for_append(disk: &mut Disk, end: u64) -> Result<()> {
    disk.wal.set_len(end)?;
    disk.wal.seek(SeekFrom::Start(end))?;
    disk.wal.sync_all()?;
    Ok(())
}
