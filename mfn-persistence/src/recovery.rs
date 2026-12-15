use super::{
    checkpoint::Restore,
    frame::Record,
    scan,
    segments::{Disk, View},
    state::Entry,
    Event, JournalConfig, PersistenceError, Result,
};
use mfn_core::v2::{ReceiptState, MAX_FRAME_BYTES, OPERATION_WINDOW_US};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    fs::File,
    io::Read,
};
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct Recovery {
    pub committed_sequence: u64,
    pub events_replayed: usize,
    pub discarded_tail_bytes: u64,
    pub checkpoint_sequence: u64,
}

pub(crate) struct Recovered {
    pub report: Recovery,
    pub ledger: HashMap<mfn_core::v2::OperationId, Entry>,
    pub expirations: BinaryHeap<Reverse<(u64, mfn_core::v2::OperationId)>>,
    pub committed: Option<std::sync::Arc<crate::checkpoint::CommittedSnapshot>>,
}

pub(crate) fn recover<F>(
    disk: &mut Disk,
    config: &JournalConfig,
    mut restore: F,
) -> Result<Recovered>
where
    F: FnMut(Restore<'_>) -> Result<()>,
{
    let mut view = disk.view()?;
    view.verify()?;
    let mut recovered = Recovered {
        report: Recovery::default(),
        ledger: HashMap::new(),
        expirations: BinaryHeap::new(),
        committed: prepare_committed(&view, disk)?,
    };
    restore_snapshot(&view, config, &mut recovered, &mut restore)?;
    let scan = replay_view(&mut view, None, config, |event| {
        insert_entry(
            &mut recovered,
            Entry {
                receipt: event.receipt.clone(),
                hash: event.intent_hash,
            },
            config,
        )?;
        restore(Restore::Event(event))
    })?;
    recovered.report.committed_sequence = scan.sequence;
    recovered.report.events_replayed = scan.events;
    recovered.report.discarded_tail_bytes = disk.wal.metadata()?.len() - scan.committed_end;
    // Truncate only after EVERY committed source and layer callback validates.
    crate::segments::position_for_append(disk, scan.committed_end)?;
    disk.sequence = scan.sequence;
    Ok(recovered)
}

fn restore_snapshot<F>(
    view: &View,
    config: &JournalConfig,
    recovered: &mut Recovered,
    restore: &mut F,
) -> Result<()>
where
    F: FnMut(Restore<'_>) -> Result<()>,
{
    let Some(committed) = recovered.committed.clone() else {
        return Ok(());
    };
    let snapshot = committed.reader();
    recovered.report.checkpoint_sequence = snapshot.metadata.boundary.sequence;
    snapshot.canonical(|key, value| {
        restore(Restore::Canonical {
            boundary: snapshot.metadata.boundary,
            key,
            value,
        })
    })?;
    snapshot.receipts(|key, value| {
        let entry: Entry = serde_json::from_slice(value)?;
        if key != entry.receipt.operation_id.as_uuid().to_string().as_bytes()
            || entry.receipt.store_generation != view.manifest.body.store_generation
            || entry.receipt.sequence > snapshot.metadata.boundary.sequence
            || entry.receipt.sequence == 0
            || entry.receipt.writer_epoch.is_nil()
        {
            return Err(PersistenceError::Corrupt("checkpoint receipt identity"));
        }
        insert_entry(recovered, entry, config)
    })
}

pub(crate) fn replay_view<F>(
    view: &mut View,
    through: Option<u64>,
    config: &JournalConfig,
    mut replay: F,
) -> Result<scan::Scan>
where
    F: FnMut(&Event) -> Result<()>,
{
    let root = &view.manifest.body;
    let after = root.snapshot.as_ref().map_or(0, |s| s.covered_sequence);
    let mut total = scan::Scan {
        sequence: after,
        committed_end: 24,
        events: 0,
    };
    for (index, file) in view.files.iter_mut().enumerate() {
        let segment = root.sealed_segments.get(index);
        let start = segment.map_or(root.active_starting_sequence, |s| s.starting_sequence);
        let end = segment.map(|s| s.ending_sequence);
        if through.is_some_and(|target| total.sequence >= target) {
            break;
        }
        if crate::files::read_header(file)? != root.store_generation {
            return Err(PersistenceError::Corrupt("segment generation mismatch"));
        }
        let range = scan::Range {
            generation: root.store_generation,
            start,
            after,
            through: match (end, through) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
        };
        let report = scan::segment(file, range, config, &mut replay)?;
        let entire = end.is_some_and(|end| through.is_none_or(|target| target >= end));
        if entire
            && (Some(report.sequence) != end || report.committed_end != file.metadata()?.len())
        {
            return Err(PersistenceError::Corrupt("sealed segment boundary"));
        }
        total.sequence = through.map_or(report.sequence, |target| target.min(report.sequence));
        total.committed_end = report.committed_end;
        total.events += report.events;
    }
    Ok(total)
}

fn insert_entry(recovered: &mut Recovered, entry: Entry, config: &JournalConfig) -> Result<()> {
    if entry.receipt.state != ReceiptState::Committed {
        return Err(PersistenceError::Corrupt("checkpoint receipt state"));
    }
    let id = entry.receipt.operation_id;
    let expiry = id.issued_at_us()?.saturating_add(OPERATION_WINDOW_US);
    if expiry < mfn_core::current_timestamp() {
        return Ok(());
    }
    if recovered.ledger.contains_key(&id) {
        return Err(PersistenceError::Corrupt("duplicate operation ID"));
    }
    if recovered.ledger.len() >= config.max_receipts {
        return Err(PersistenceError::Capacity);
    }
    recovered
        .ledger
        .try_reserve(1)
        .map_err(|_| PersistenceError::Capacity)?;
    recovered
        .expirations
        .try_reserve(1)
        .map_err(|_| PersistenceError::Capacity)?;
    recovered.ledger.insert(id, entry);
    recovered.expirations.push(Reverse((expiry, id)));
    Ok(())
}

pub(crate) fn read_record(file: &mut File) -> Result<Option<(Record, usize)>> {
    let mut prefix = [0_u8; 12];
    if !read_complete(file, &mut prefix)? {
        return Ok(None);
    }
    let length = u32::from_le_bytes(prefix[..4].try_into().unwrap()) as usize;
    let inverse = u32::from_le_bytes(prefix[4..8].try_into().unwrap());
    if inverse != !(length as u32) {
        return Err(PersistenceError::Corrupt("record length complement"));
    }
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(PersistenceError::Corrupt("record length"));
    }
    let mut body = vec![0_u8; length];
    if !read_complete(file, &mut body)? {
        return Ok(None);
    }
    let expected = u32::from_le_bytes(prefix[8..].try_into().unwrap());
    if crc32fast::hash(&body) != expected {
        return Err(PersistenceError::Corrupt("record checksum"));
    }
    let value = mfn_core::v2::strict_json(&body)?;
    Ok(Some((serde_json::from_value(value)?, length + 12)))
}

fn read_complete(file: &mut File, buffer: &mut [u8]) -> Result<bool> {
    match file.read_exact(buffer) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn validate_event(event: &Event, generation: Uuid, sequence: u64) -> Result<()> {
    if event.receipt.store_generation != generation || event.receipt.writer_epoch.is_nil() {
        return Err(PersistenceError::Corrupt("receipt store/epoch"));
    }
    if event.receipt.sequence != sequence || event.receipt.state != ReceiptState::Accepted {
        return Err(PersistenceError::Corrupt("event sequence/state"));
    }
    event.receipt.operation_id.issued_at_us()?;
    if !event.payload.is_object() {
        return Err(PersistenceError::Corrupt(
            "mutation effect must be an object",
        ));
    }
    Ok(())
}

pub(crate) fn validate_group(pending: &[Event], sequence: u64, count: usize) -> Result<()> {
    if pending.is_empty()
        || count != pending.len()
        || pending.last().unwrap().receipt.sequence != sequence
    {
        return Err(PersistenceError::Corrupt("commit boundary"));
    }
    Ok(())
}

fn prepare_committed(
    view: &View,
    disk: &Disk,
) -> Result<Option<std::sync::Arc<crate::checkpoint::CommittedSnapshot>>> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    view.reader()?
        .map(|reader| {
            crate::checkpoint::CommittedSnapshot::verified(
                reader,
                std::sync::Arc::clone(&disk.failure),
                deadline,
            )
        })
        .transpose()
}
