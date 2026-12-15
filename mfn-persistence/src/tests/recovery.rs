use super::{open, stop, submit};
use crate::{
    frame::{encode, Record},
    Event, Journal, JournalConfig, PersistenceError,
};
use mfn_core::v2::{OperationId, ReceiptState};
use serde_json::json;
use std::{fs::OpenOptions, io::Write};

#[test]
fn complete_uncommitted_tail_is_discarded_without_replaying_it() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    let first = submit(&journal, "committed");
    stop(&mut journal);
    let mut receipt = first.clone();
    receipt.sequence += 1;
    receipt.operation_id = OperationId::new();
    receipt.state = ReceiptState::Accepted;
    let event = Event {
        receipt,
        intent_hash: [0; 32],
        payload: json!({"uncommitted": true}),
    };
    let tail = encode(&Record::Event(event)).unwrap();
    let mut file = OpenOptions::new()
        .append(true)
        .open(directory.path().join("journal.v2"))
        .unwrap();
    file.write_all(&tail).unwrap();
    file.sync_all().unwrap();
    let mut replayed = Vec::new();
    let (mut recovered, report) =
        Journal::open(directory.path(), JournalConfig::default(), |event| {
            replayed.push(event.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(report.events_replayed, 1);
    assert_eq!(report.discarded_tail_bytes, tail.len() as u64);
    assert_eq!(replayed[0].payload["key"], "committed");
    stop(&mut recovered);
}

#[test]
fn incomplete_final_frame_is_truncated_at_the_last_committed_group() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    submit(&journal, "retained");
    stop(&mut journal);
    let path = directory.path().join("journal.v2");
    let original = std::fs::metadata(&path).unwrap().len();
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(&[1, 2, 3]).unwrap();
    file.sync_all().unwrap();
    let (mut recovered, report) =
        Journal::open(directory.path(), JournalConfig::default(), |_| Ok(())).unwrap();
    assert_eq!(report.discarded_tail_bytes, 3);
    assert_eq!(std::fs::metadata(path).unwrap().len(), original);
    stop(&mut recovered);
}

#[test]
fn complete_checksum_or_length_corruption_is_not_silently_truncated() {
    let _isolation = super::serial();
    for index in [24, 24 + 8, 24 + 15] {
        let directory = super::tempdir();
        let mut journal = open(directory.path());
        submit(&journal, "retained");
        stop(&mut journal);
        let path = directory.path().join("journal.v2");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[index] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        assert!(Journal::open(directory.path(), JournalConfig::default(), |_| Ok(())).is_err());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn orphan_commit_marker_fails_recovery_instead_of_being_ignored() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    stop(&mut journal);
    let marker = encode(&Record::Commit {
        sequence: 1,
        count: 1,
    })
    .unwrap();
    let mut file = OpenOptions::new()
        .append(true)
        .open(directory.path().join("journal.v2"))
        .unwrap();
    file.write_all(&marker).unwrap();
    file.sync_all().unwrap();
    assert!(matches!(
        Journal::open(directory.path(), JournalConfig::default(), |_| Ok(())),
        Err(PersistenceError::Corrupt(_))
    ));
}

#[test]
fn legacy_storage_and_symlinks_are_preserved_and_rejected() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let legacy = directory.path().join("legacy.aof");
    std::fs::write(&legacy, "original data").unwrap();
    assert!(matches!(
        Journal::open(directory.path(), JournalConfig::default(), |_| Ok(())),
        Err(PersistenceError::LegacyStorage)
    ));
    assert_eq!(std::fs::read_to_string(legacy).unwrap(), "original data");
    let link = directory.path().join("linked");
    std::os::unix::fs::symlink(directory.path(), &link).unwrap();
    assert!(Journal::open(&link, JournalConfig::default(), |_| Ok(())).is_err());
}

#[test]
fn failed_replay_does_not_modify_the_journal() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut journal = open(directory.path());
    submit(&journal, "retained");
    stop(&mut journal);
    let path = directory.path().join("journal.v2");
    let bytes = std::fs::read(&path).unwrap();
    assert!(
        Journal::open(directory.path(), JournalConfig::default(), |_| Err(
            PersistenceError::Corrupt("application state")
        ))
        .is_err()
    );
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}
