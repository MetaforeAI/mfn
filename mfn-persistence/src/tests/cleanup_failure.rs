//! A leftover the process cannot remove at open (a marked candidate that is
//! a directory, a temporary in a pin directory it may not write) is left and
//! reported with its name; the store opens with its data whole, and the next
//! open tries again.
use super::*;
use std::os::unix::fs::PermissionsExt;

fn fold(txn: &mut crate::checkpoint::CheckpointTxn<'_>, event: &crate::Event) -> crate::Result<()> {
    let key = event.payload["key"].as_str().unwrap_or("none");
    txn.put(key.as_bytes(), b"1")
}

/// Two events folded into a checkpoint, a lease (so `pins/` exists), a
/// third event in the journal.
async fn store(path: &Path) {
    let (mut journal, _) = Journal::open_state(path, JournalConfig::default(), |_| Ok(())).unwrap();
    for key in ["k0", "k1", "k2"] {
        let receipt = submit(&journal, key);
        journal
            .await_commit(&receipt, Duration::from_secs(5))
            .await
            .unwrap();
        if key == "k1" {
            journal.checkpoint(path, fold).unwrap();
            journal.pin_checkpoint(uuid::Uuid::new_v4()).unwrap();
        }
    }
    stop(&mut journal);
}

/// Opens the store and reads every key back: rows, then events.
fn try_open_and_read(path: &Path) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    let restore = |item: crate::checkpoint::Restore<'_>| {
        keys.push(match item {
            crate::checkpoint::Restore::Canonical { key, .. } => {
                String::from_utf8(key.to_vec()).unwrap()
            }
            crate::checkpoint::Restore::Event(event) => {
                event.payload["key"].as_str().unwrap().to_owned()
            }
        });
        Ok(())
    };
    let opened = Journal::open_state(path, JournalConfig::default(), restore);
    let (mut journal, _) = opened.map_err(|error| format!("the open failed: {error:?}"))?;
    stop(&mut journal);
    Ok(keys)
}

fn open_and_read(path: &Path) -> Vec<String> {
    try_open_and_read(path).unwrap()
}

#[tokio::test]
async fn a_candidate_that_cannot_be_removed_does_not_keep_the_store_closed() {
    let directory = tempdir();
    let path = directory.path();
    store(path).await;
    let name = format!("checkpoint-{}.mdb", uuid::Uuid::new_v4());
    std::fs::create_dir(path.join(&name)).unwrap();
    std::fs::write(path.join(&name).join("held"), b"x").unwrap();
    let marker = path.join(format!("{name}.candidate"));
    std::fs::write(&marker, b"").unwrap();
    for open in 0..2 {
        assert_eq!(open_and_read(path), ["k0", "k1", "k2"], "open {open}");
        assert!(path.join(&name).is_dir() && marker.exists(), "open {open}");
    }
    let body = crate::manifest::load(path).unwrap().body;
    let reported = crate::checkpoint::collect_candidates(path, &body);
    assert!(
        reported.len() == 1 && reported[0].starts_with(&format!("{name}: ")),
        "{reported:?}"
    );
    std::fs::remove_dir_all(path.join(&name)).unwrap();
    std::fs::write(path.join(&name), b"half built").unwrap();
    assert_eq!(open_and_read(path), ["k0", "k1", "k2"]);
    assert!(
        !path.join(&name).exists() && !marker.exists(),
        "the next open"
    );
}

#[tokio::test]
async fn a_temporary_that_cannot_be_removed_does_not_keep_the_store_closed() {
    let directory = tempdir();
    let path = directory.path();
    store(path).await;
    let pins = path.join("pins");
    let temporary = pins.join(format!("pending-{}", uuid::Uuid::new_v4()));
    std::fs::write(&temporary, b"{}").unwrap();
    std::fs::set_permissions(&pins, std::fs::Permissions::from_mode(0o500)).unwrap();
    let opens: Vec<_> = (0..2).map(|_| try_open_and_read(path)).collect();
    let reported = crate::manifest::io::collect_temporaries(&pins, "pins/");
    std::fs::set_permissions(&pins, std::fs::Permissions::from_mode(0o700)).unwrap();
    let whole = Ok(vec!["k0".to_owned(), "k1".into(), "k2".into()]);
    assert_eq!(opens, [whole.clone(), whole]);
    let name = temporary
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let named = reported.len() == 1 && reported[0].starts_with(&format!("pins/{name}: "));
    assert!(named, "{reported:?}");
    assert!(temporary.exists(), "left for the next open");
    assert_eq!(open_and_read(path), ["k0", "k1", "k2"]);
    assert!(!temporary.exists(), "the next open removes it");
}
