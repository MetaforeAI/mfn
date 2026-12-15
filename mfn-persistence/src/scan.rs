//! Bounded group scanner shared by recovery, reconstruction and backup checks.
use crate::{frame::Record, recovery, Event, JournalConfig, PersistenceError, Result};
use mfn_core::v2::ReceiptState;
use std::{
    fs::File,
    io::{Seek, SeekFrom},
};
use uuid::Uuid;

pub(crate) struct Scan {
    pub sequence: u64,
    pub committed_end: u64,
    pub events: usize,
}

pub(crate) struct Range {
    pub generation: Uuid,
    pub start: u64,
    pub after: u64,
    pub through: Option<u64>,
}

pub(crate) fn segment<F>(
    file: &mut File,
    range: Range,
    config: &JournalConfig,
    mut replay: F,
) -> Result<Scan>
where
    F: FnMut(&Event) -> Result<()>,
{
    file.seek(SeekFrom::Start(24))?;
    let mut report = Scan {
        sequence: range.start - 1,
        committed_end: 24,
        events: 0,
    };
    let (mut pending, mut bytes) = (Vec::new(), 0);
    while range.through.is_none_or(|end| report.sequence < end) {
        let Some((record, size)) = recovery::read_record(file)? else {
            break;
        };
        match record {
            Record::Event(event) => {
                append(
                    &mut pending,
                    &mut bytes,
                    &report,
                    event,
                    size,
                    &range,
                    config,
                )?;
            }
            Record::Commit { sequence, count } => {
                recovery::validate_group(&pending, sequence, count)?;
                apply(&mut pending, &range, &mut replay, &mut report)?;
                report.sequence = sequence;
                report.committed_end = file.stream_position()?;
                pending.clear();
                bytes = 0;
            }
        }
    }
    if range.through.is_some_and(|end| report.sequence < end) {
        return Err(PersistenceError::Corrupt("missing committed boundary"));
    }
    Ok(report)
}

fn append(
    pending: &mut Vec<Event>,
    bytes: &mut usize,
    report: &Scan,
    event: Event,
    size: usize,
    range: &Range,
    config: &JournalConfig,
) -> Result<()> {
    let next = report
        .sequence
        .checked_add(pending.len() as u64)
        .and_then(|n| n.checked_add(1))
        .ok_or(PersistenceError::Capacity)?;
    recovery::validate_event(&event, range.generation, next)?;
    *bytes += size;
    if pending.len() >= config.max_events || *bytes > config.max_bytes {
        return Err(PersistenceError::Corrupt("unbounded commit group"));
    }
    pending
        .try_reserve(1)
        .map_err(|_| PersistenceError::Capacity)?;
    pending.push(event);
    Ok(())
}

fn apply<F>(pending: &mut [Event], range: &Range, replay: &mut F, report: &mut Scan) -> Result<()>
where
    F: FnMut(&Event) -> Result<()>,
{
    for event in pending {
        if event.receipt.sequence <= range.after {
            continue;
        }
        if range
            .through
            .is_some_and(|end| event.receipt.sequence > end)
        {
            break;
        }
        event.receipt.state = ReceiptState::Committed;
        replay(event)?;
        report.events += 1;
    }
    Ok(())
}
