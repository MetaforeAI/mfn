use super::{frame::MAGIC, PersistenceError, Result};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use uuid::Uuid;

pub(crate) struct Files {
    pub disk: std::sync::Arc<std::sync::Mutex<super::segments::Disk>>,
    pub failure: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub lock: File,
    pub generation: Uuid,
}

pub(crate) fn open(directory: &Path, owner: &str) -> Result<Files> {
    private_directory(directory)?;
    let lock_path = directory.join("writer.lock");
    let lock = private_file(&lock_path, !lock_path.try_exists()?)?;
    lock.try_lock().map_err(|_| PersistenceError::Locked)?;
    let root_exists = directory.join("manifest.v2.json").try_exists()?;
    let journal_exists = directory.join("journal.v2").try_exists()?;
    if !root_exists && journal_exists {
        return Err(PersistenceError::LegacyStorage);
    }
    if !root_exists {
        reject_legacy(directory)?;
    }
    intent_format(directory, root_exists)?;
    let active = if root_exists {
        super::manifest::load(directory)?.body.active_path
    } else {
        "journal.v2".into()
    };
    let mut wal = private_file(&directory.join(active), !root_exists)?;
    let generation = if root_exists {
        read_header(&mut wal)?
    } else {
        create_header(&mut wal, directory)?
    };
    let disk = super::segments::open(directory, wal, generation, !root_exists, owner)?;
    Ok(Files {
        failure: std::sync::Arc::clone(&disk.failure),
        disk: std::sync::Arc::new(std::sync::Mutex::new(disk)),
        lock,
        generation,
    })
}

pub(crate) use crate::ownership::private_directory;

pub(crate) fn private_file(path: &Path, create: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW);
    if create {
        options.create_new(true);
    }
    let file = options.open(path)?;
    private_regular(&file)?;
    Ok(file)
}

pub(crate) fn private_regular(file: &File) -> Result<()> {
    let metadata = file.metadata()?;
    let uid = unsafe { libc::geteuid() };
    if !metadata.is_file() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(PersistenceError::Config(
            "journal files must be owned private regular files",
        ));
    }
    Ok(())
}

fn reject_legacy(path: &Path) -> Result<()> {
    for entry in std::fs::read_dir(path)? {
        let name = entry?.file_name();
        if name != "writer.lock" && name != "intent.v2" {
            return Err(PersistenceError::LegacyStorage);
        }
    }
    Ok(())
}

// Explicitly reject journals from the pre-freeze JSON-text hashing prototype.
// No inferred migration or accidental retries under a different hash contract.
fn intent_format(directory: &Path, existing_journal: bool) -> Result<()> {
    const FORMAT: &[u8] = b"MFN-CI2\n";
    let path = directory.join("intent.v2");
    let exists = path.try_exists()?;
    if existing_journal && !exists {
        return Err(PersistenceError::LegacyStorage);
    }
    let mut file = private_file(&path, !exists)?;
    if !exists {
        file.write_all(FORMAT)?;
        file.sync_all()?;
        File::open(directory)?.sync_all()?;
        return Ok(());
    }
    let mut bytes = [0; 8];
    file.read_exact(&mut bytes)
        .map_err(|_| PersistenceError::LegacyStorage)?;
    if bytes != FORMAT || file.metadata()?.len() != FORMAT.len() as u64 {
        return Err(PersistenceError::LegacyStorage);
    }
    Ok(())
}

fn create_header(file: &mut File, directory: &Path) -> Result<Uuid> {
    let generation = Uuid::new_v4();
    file.write_all(MAGIC)?;
    file.write_all(generation.as_bytes())?;
    file.sync_all()?;
    File::open(directory)?.sync_all()?;
    Ok(generation)
}

pub(crate) fn read_header(file: &mut File) -> Result<Uuid> {
    let mut header = [0_u8; 24];
    file.read_exact(&mut header)
        .map_err(|_| PersistenceError::LegacyStorage)?;
    if &header[..8] != MAGIC {
        return Err(PersistenceError::LegacyStorage);
    }
    let generation = Uuid::from_bytes(header[8..].try_into().unwrap());
    if generation.is_nil() {
        return Err(PersistenceError::Corrupt("nil store generation"));
    }
    Ok(generation)
}
