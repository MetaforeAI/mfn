//! A process killed inside an atomic write (a manifest or a lease) leaves its
//! `pending-<UUID>` temporary. The next open, holding the writer lock,
//! removes exactly those, in the store and under `pins/`, and nothing else.
use super::*;
use serde_json::Value;
use std::{collections::BTreeSet, path::PathBuf};

/// Every name in the store, those under `pins/` as `pins/<name>`.
pub(super) fn listing(directory: &Path) -> BTreeSet<String> {
    let names = |path: &Path| -> Vec<String> {
        std::fs::read_dir(path).map_or_else(
            |_| Vec::new(),
            |entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            },
        )
    };
    let pins = names(&directory.join("pins"))
        .into_iter()
        .map(|name| format!("pins/{name}"));
    names(directory).into_iter().chain(pins).collect()
}

fn paths_in(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            out.extend(map.get("path").and_then(Value::as_str).map(str::to_owned));
            map.values().for_each(|inner| paths_in(inner, out));
        }
        Value::Array(items) => items.iter().for_each(|inner| paths_in(inner, out)),
        _ => {}
    }
}

/// The manifest and every lease.
pub(super) fn roots(directory: &Path) -> Vec<PathBuf> {
    let leases = listing(directory)
        .into_iter()
        .filter(|name| name.starts_with("pins/") && name.ends_with(".json"))
        .map(|name| directory.join(name));
    std::iter::once(directory.join("manifest.v2.json"))
        .chain(leases)
        .collect()
}

pub(super) fn read_value(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Every file the manifest or a lease names.
fn referenced(directory: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for root in roots(directory) {
        paths_in(&read_value(&root), &mut out);
    }
    out
}

/// Three checkpoints, a lease pinning the second store state.
async fn store_with_checkpoints_and_a_lease(path: &Path) {
    let mut journal = open(path);
    for round in 0..3 {
        let receipt = submit(&journal, &format!("k{round}"));
        journal
            .await_commit(&receipt, Duration::from_secs(5))
            .await
            .unwrap();
        if round == 1 {
            journal.pin_checkpoint(uuid::Uuid::new_v4()).unwrap();
        }
        journal.checkpoint(path, |_, _| Ok(())).unwrap();
    }
    stop(&mut journal);
}

fn plant(path: &Path, names: &[String]) {
    for name in names {
        std::fs::write(path.join(name), b"{\"half\": \"written\"}").unwrap();
    }
}

/// Temporaries the owner's own atomic write names, and names it never
/// writes: other spellings of a UUID, other prefixes, a directory.
fn planted(path: &Path) -> (Vec<String>, Vec<String>) {
    let id = || uuid::Uuid::new_v4();
    let temporaries = vec![
        format!("pending-{}", id()),
        format!("pending-{}", id()),
        format!("pins/pending-{}", id()),
    ];
    let kept = vec![
        "pending-notauuid".to_owned(),
        format!("pending-{}", id().simple()),
        format!("pending-{}", id().hyphenated().to_string().to_uppercase()),
        format!("pending-{}.json", id()),
        format!("pending-checkpoint-{}.mdb", id()),
        format!("xpending-{}", id()),
        format!("pins/pending-{}-x", id()),
    ];
    plant(path, &temporaries);
    plant(path, &kept);
    let directory = format!("pending-{}", id());
    std::fs::create_dir(path.join(&directory)).unwrap();
    let mut kept = kept;
    kept.push(directory);
    (temporaries, kept)
}

#[tokio::test]
async fn an_open_removes_exactly_the_temporaries_of_killed_atomic_writes() {
    let directory = tempdir();
    let path = directory.path();
    store_with_checkpoints_and_a_lease(path).await;
    let named = referenced(path);
    let (temporaries, kept) = planted(path);
    let before = listing(path);
    let (mut journal, _) = Journal::open(path, JournalConfig::default(), |_| Ok(())).unwrap();
    stop(&mut journal);
    drop(journal);
    let after = listing(path);
    for name in &temporaries {
        assert!(!after.contains(name), "{name} survived the open: {after:?}");
    }
    let expected: BTreeSet<String> = before
        .into_iter()
        .filter(|name| !temporaries.contains(name))
        .collect();
    assert_eq!(after, expected, "the open changed other files");
    assert!(kept.iter().all(|name| after.contains(name)));
    let count = |prefix: &str| named.iter().filter(|name| name.starts_with(prefix)).count();
    let pinned_and_published = count("checkpoint-") >= 2 && count("pin-wal-") == 1;
    assert!(pinned_and_published, "{named:?}");
    let missing: Vec<_> = named.iter().filter(|name| !after.contains(*name)).collect();
    assert!(
        missing.is_empty(),
        "named by a manifest or lease: {missing:?}"
    );
}
