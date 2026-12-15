//! Real kills: a child process admits events (each acknowledged only after
//! commit), checkpoints every second event, pins a lease every third and
//! releases one every second; the parent kills it with SIGKILL at a random
//! moment, opens the store and checks it, 80 times. After every kill: the
//! open succeeds; every acknowledged event is read once; nothing read before
//! is gone; at most one event (the one in flight) is new; no candidate marker,
//! no unreferenced checkpoint file and no `pending-` temporary survives the
//! open; every file the manifest or a lease needs exists.
use super::temporaries::{listing, read_value, roots};
use super::*;
use std::{
    collections::BTreeSet,
    io::Write,
    process::{Child, Command, Stdio},
    time::Instant,
};

const ROUNDS: usize = 80;

fn appending(path: &str) -> std::fs::File {
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .unwrap()
}

fn fold(txn: &mut crate::checkpoint::CheckpointTxn<'_>, event: &crate::Event) -> crate::Result<()> {
    let key = event.payload["key"].as_str().unwrap_or("none");
    txn.put(format!("c/{key}").as_bytes(), b"1")
}

/// After event `n`: a checkpoint, a pin, a release, as `n` says.
fn churn(journal: &Journal, path: &Path, n: u64, held: &mut Vec<uuid::Uuid>, ops: &mut impl Write) {
    if n.is_multiple_of(2) && journal.checkpoint(path, fold).is_ok() {
        writeln!(ops, "c").unwrap();
    }
    let id = uuid::Uuid::new_v4();
    if n.is_multiple_of(3) && held.len() < 4 && journal.pin_checkpoint(id).is_ok() {
        held.push(id);
        writeln!(ops, "p").unwrap();
    }
    let release = !n.is_multiple_of(2) && !held.is_empty();
    if release && journal.release_checkpoint(held.remove(0)).is_ok() {
        writeln!(ops, "r").unwrap();
    }
}

#[tokio::test]
async fn kill_rounds_child() {
    let _isolation = serial_async().await;
    let (Ok(path), Ok(acks), Ok(start)) = (
        std::env::var("MFN_KILL_ROUNDS_DIR"),
        std::env::var("MFN_KILL_ROUNDS_ACKS"),
        std::env::var("MFN_KILL_ROUNDS_START"),
    ) else {
        return;
    };
    let path = Path::new(&path);
    let (mut ack, mut ops) = (appending(&acks), appending(&format!("{acks}.ops")));
    // Canonical rows of earlier checkpoints are the restorer's; none needed here.
    let (journal, _) = Journal::open_state(path, JournalConfig::default(), |_| Ok(())).unwrap();
    let mut held = Vec::new();
    let mut n: u64 = start.parse().unwrap();
    loop {
        let receipt = submit(&journal, &format!("k{n}"));
        let committed = journal
            .await_commit(&receipt, Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(committed.state, mfn_core::v2::ReceiptState::Committed);
        writeln!(ack, "{n}").unwrap();
        n += 1;
        churn(&journal, path, n, &mut held, &mut ops);
    }
}

struct Run {
    rng: u64,
    next_key: u64,
    earlier: BTreeSet<u64>,
    temporaries_left: usize,
}

fn acknowledged(acks: &Path) -> BTreeSet<u64> {
    let text = std::fs::read_to_string(acks).unwrap_or_default();
    text.lines().map(|line| line.parse().unwrap()).collect()
}

fn spawn_child(directory: &Path, acks: &Path, start: u64) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::kill_rounds::kill_rounds_child",
            "--nocapture",
        ])
        .env("MFN_KILL_ROUNDS_DIR", directory)
        .env("MFN_KILL_ROUNDS_ACKS", acks)
        .env("MFN_KILL_ROUNDS_START", start.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// Lets the child acknowledge three more events, then kills it at a random
/// moment up to 250 ms later.
fn kill_after_progress(directory: &Path, acks: &Path, run: &mut Run, round: usize) {
    let mut child = spawn_child(directory, acks, run.next_key);
    run.rng = run
        .rng
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    let before = acknowledged(acks).len();
    let started = Instant::now();
    while acknowledged(acks).len() < before + 3 {
        let status = child.try_wait().unwrap();
        assert!(
            status.is_none(),
            "round {round}: the child exited: {status:?}"
        );
        let slow = started.elapsed() > Duration::from_secs(60);
        assert!(!slow, "round {round}: the child made no progress");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis((run.rng >> 40) % 250));
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Opens the killed store; every key read, checkpoint rows and events.
fn open_and_read(directory: &Path, round: usize) -> Vec<u64> {
    let mut keys = Vec::new();
    let restore = |item: crate::checkpoint::Restore<'_>| {
        let key = match item {
            crate::checkpoint::Restore::Canonical { key, .. } => {
                String::from_utf8(key[2..].to_vec()).unwrap()
            }
            crate::checkpoint::Restore::Event(event) => {
                event.payload["key"].as_str().unwrap().to_owned()
            }
        };
        keys.push(key[1..].parse().unwrap());
        Ok(())
    };
    let opened = Journal::open_state(directory, JournalConfig::default(), restore);
    let (mut journal, _) = opened.unwrap_or_else(|e| panic!("round {round}: open: {e:?}"));
    stop(&mut journal);
    keys
}

fn check_events(acked: &BTreeSet<u64>, keys: &[u64], run: &mut Run, round: usize) {
    let read: BTreeSet<u64> = keys.iter().copied().collect();
    assert_eq!(read.len(), keys.len(), "round {round}: an event read twice");
    let lost: Vec<_> = acked.difference(&read).collect();
    assert!(
        lost.is_empty(),
        "round {round}: acknowledged, missing: {lost:?}"
    );
    let gone: Vec<_> = run.earlier.difference(&read).collect();
    assert!(
        gone.is_empty(),
        "round {round}: read before, gone: {gone:?}"
    );
    let known: BTreeSet<u64> = acked.union(&run.earlier).copied().collect();
    let fresh = read.difference(&known).count();
    assert!(
        fresh <= 1,
        "round {round}: {fresh} events new (one in flight allowed)"
    );
    run.next_key = read.iter().max().map_or(0, |max| max + 1).max(run.next_key);
    run.earlier = read;
}

/// The files a body needs: its snapshot, sealed segments and active file.
/// A retired file may already be gone: its deletion precedes the manifest
/// write that forgets it.
fn needed_by(body: &serde_json::Value, out: &mut BTreeSet<String>) {
    let segments = body["sealed_segments"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let paths = segments
        .iter()
        .map(|segment| &segment["file"]["path"])
        .chain([&body["snapshot"]["file"]["path"], &body["active_path"]]);
    out.extend(paths.filter_map(|path| path.as_str().map(str::to_owned)));
}

/// What the manifest and every lease need, and every file they name.
fn needed_and_named(directory: &Path) -> (BTreeSet<String>, String) {
    let mut needed = BTreeSet::new();
    let mut named = String::new();
    for root in roots(directory) {
        let value = read_value(&root);
        named += &value.to_string();
        let is_lease = value.get("lease_id").is_some();
        let body = if is_lease {
            &value["manifest"]["body"]
        } else {
            &value["body"]
        };
        needed_by(body, &mut needed);
        needed.extend(value["active_file"]["path"].as_str().map(str::to_owned));
    }
    (needed, named)
}

fn check_files(directory: &Path, round: usize) {
    let files = listing(directory);
    let leftover = |name: &&String| {
        name.ends_with(".candidate")
            || name.starts_with("pending-")
            || name.starts_with("pins/pending-")
    };
    let left: Vec<_> = files.iter().filter(leftover).collect();
    assert!(
        left.is_empty(),
        "round {round}: survived the open: {left:?}"
    );
    let (needed, named) = needed_and_named(directory);
    let missing: Vec<_> = needed
        .iter()
        .filter(|name| !files.contains(*name))
        .collect();
    assert!(
        missing.is_empty(),
        "round {round}: needed, missing: {missing:?}"
    );
    let stray: Vec<_> = files
        .iter()
        .filter(|name| name.starts_with("checkpoint-"))
        .filter(|name| !named.contains(&format!("\"{name}\"")))
        .collect();
    assert!(stray.is_empty(), "round {round}: unreferenced: {stray:?}");
}

#[test]
fn real_kills_between_seal_pin_release_and_checkpoint_leave_an_openable_store() {
    let _isolation = serial();
    let (directory, scratch) = (tempdir(), tempdir());
    let acks = scratch.path().join("acks");
    let mut run = Run {
        rng: 0x9e37_79b9_7f4a_7c15,
        next_key: 0,
        earlier: BTreeSet::new(),
        temporaries_left: 0,
    };
    for round in 0..ROUNDS {
        kill_after_progress(directory.path(), &acks, &mut run, round);
        let pending = |name: &&String| name.contains("pending-");
        run.temporaries_left += listing(directory.path()).iter().filter(pending).count();
        let keys = open_and_read(directory.path(), round);
        check_events(&acknowledged(&acks), &keys, &mut run, round);
        check_files(directory.path(), round);
    }
    let ops = std::fs::read_to_string(format!("{}.ops", acks.display())).unwrap_or_default();
    let count = |op: char| ops.chars().filter(|c| *c == op).count();
    eprintln!(
        "KILLS {ROUNDS}: {} events, {} checkpoints, {} pins, {} releases; \
         {} temporaries left by the kills, none after an open",
        run.next_key,
        count('c'),
        count('p'),
        count('r'),
        run.temporaries_left
    );
}
