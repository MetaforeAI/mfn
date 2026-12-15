//! Authored owned-process scenarios. No test is skipped for missing services.
mod native_support;
use mfn_binary_protocol::v2::Status;
use mfn_core::v2::{Durability, ReceiptState};
use native_support::{directory, exchange, experience, request, successors, Process};
use serde_json::json;

const LAST: &str = "18446744073709551615";

#[test]
fn both_termination_signals_drain_accepted_experiences_and_restart_the_same_receipt() {
    for signal in [libc::SIGINT, libc::SIGTERM] {
        signal_restart(signal);
    }
}

fn signal_restart(signal: libc::c_int) {
    let root = directory();
    let mut owner = Process::start(root.path(), None);
    let mut stream = owner.connect(root.path());
    let pool = request("pool.put", Some("a"), json!({"capacity": 10}));
    assert_eq!(exchange(&mut stream, &pool).status, Status::Committed);
    let mut observe = experience(&[LAST], &["7"]);
    observe.durability = Some(Durability::Accepted);
    let original = exchange(&mut stream, &observe);
    assert!(matches!(
        original.status,
        Status::Accepted | Status::Committed
    ));
    owner.signal(signal);
    owner.join(true);
    drop(stream);
    let mut owner = Process::start(root.path(), None);
    let mut stream = owner.connect(root.path());
    assert_eq!(successors(&mut stream, "7")[0]["memory_id"], LAST);
    let lookup = request(
        "operation.get",
        None,
        json!({"operation_id": observe.operation_id.unwrap()}),
    );
    let recovered = exchange(&mut stream, &lookup).receipts.remove(0);
    assert_eq!(recovered.sequence, original.receipts[0].sequence);
    assert_eq!(recovered.state, ReceiptState::Committed);
    owner.signal(signal);
    owner.join(true);
}

#[test]
fn actual_writer_file_size_failure_never_claims_commitment_or_clean_shutdown() {
    let root = directory();
    let mut owner = Process::start(root.path(), Some(64 * 1024));
    let mut stream = owner.connect(root.path());
    let pool = request("pool.put", Some("a"), json!({"capacity": 100_000}));
    assert_eq!(exchange(&mut stream, &pool).status, Status::Committed);
    let mut committed = Vec::new();
    let failed = (1..10_000u64).find_map(|value| {
        let memory = value.to_string();
        let response = exchange(&mut stream, &experience(&[&memory], &[]));
        if response.status == Status::Committed {
            committed.push(memory);
            return None;
        }
        Some(response)
    });
    let failed = failed.expect("the file size limit fails the writer");
    assert!(failed
        .receipts
        .iter()
        .all(|receipt| receipt.state != ReceiptState::Committed));
    let stats = exchange(&mut stream, &request("stats.get", None, json!({})))
        .result
        .unwrap();
    assert_eq!(stats["journal"]["writer_failed"], true);
    let blocked = exchange(&mut stream, &experience(&["99999"], &[]));
    assert_eq!(blocked.status, Status::Error);
    owner.signal(libc::SIGTERM);
    owner.join(false);
    drop(stream);
    let mut owner = Process::start(root.path(), None);
    let mut stream = owner.connect(root.path());
    let stats = exchange(&mut stream, &request("stats.get", None, json!({})))
        .result
        .unwrap();
    assert_eq!(
        stats["rows"],
        committed.len(),
        "only committed experiences recover"
    );
    owner.signal(libc::SIGTERM);
    owner.join(true);
}
