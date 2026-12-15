//! Canonical checkpoint keys. A pool is `0 | pool`. Everything kept by memory ID is
//! under `2 | pool | 0 | memory`, ordered by sequence, position and role: role 0 is
//! the memory's own row, role 1 a pointer to the row that follows it. Deleting a
//! memory's prefix therefore takes its rows and its pointers together.
use super::effect::Effect;

const ROW: u8 = 0;
const POINTER: u8 = 1;

pub(super) fn pool(name: &str) -> Vec<u8> {
    let mut key = vec![0];
    key.extend_from_slice(name.as_bytes());
    key
}

pub(super) fn pool_prefix(name: &str) -> Vec<u8> {
    let mut key = vec![2];
    key.extend_from_slice(name.as_bytes());
    key.push(0);
    key
}

pub(super) fn memory(name: &str, id: u64) -> Vec<u8> {
    let mut key = pool_prefix(name);
    key.extend_from_slice(&id.to_be_bytes());
    key
}

/// The first key of `memory`'s prefix at or after `sequence`.
pub(super) fn memory_at(name: &str, id: u64, sequence: u64) -> Vec<u8> {
    let mut key = memory(name, id);
    key.extend_from_slice(&sequence.to_be_bytes());
    key
}

pub(super) fn row(name: &str, id: u64, sequence: u64, position: u8) -> Vec<u8> {
    let mut key = memory_at(name, id, sequence);
    key.extend_from_slice(&[position, ROW]);
    key
}

pub(super) fn pointer(name: &str, source: u64, sequence: u64, position: u8) -> Vec<u8> {
    let mut key = memory_at(name, source, sequence);
    key.extend_from_slice(&[position, POINTER]);
    key
}

pub(super) fn canonical(effect: &Effect) -> Option<Vec<u8>> {
    match effect {
        Effect::PoolPut { pool_id, .. } => Some(pool(pool_id)),
        Effect::Row {
            pool_id,
            row: record,
        } => Some(row(
            pool_id,
            record.memory_id.get(),
            record.receipt.sequence,
            record.position,
        )),
        Effect::Pointer {
            pool_id,
            source,
            position,
            receipt,
            ..
        } => Some(pointer(pool_id, source.get(), receipt.sequence, *position)),
        _ => None,
    }
}
