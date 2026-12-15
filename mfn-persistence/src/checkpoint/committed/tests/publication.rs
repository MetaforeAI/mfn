use super::*;
use std::sync::Arc;

fn prevent_root_install(journal: &Journal, root: &Path) -> crate::Result<crate::Manifest> {
    journal.checkpoint(root, |txn, event| {
        apply(txn, event)?;
        std::fs::rename(
            root.join("manifest.v2.json"),
            root.join("retained-original-manifest"),
        )?;
        std::fs::create_dir(root.join("manifest.v2.json"))?;
        Ok(())
    })
}

#[tokio::test]
async fn failed_root_install_never_exposes_a_fully_prepared_candidate() {
    let root = directory();
    let mut journal = open(root.path());
    put(&journal, "old", "published prefix").await;
    journal.checkpoint(root.path(), apply).unwrap();
    let published = view(&journal);
    put(&journal, "new", "committed tail").await;
    assert!(matches!(
        prevent_root_install(&journal, root.path()),
        Err(PersistenceError::Io(_))
    ));
    let still_published = journal.committed.read().unwrap().clone().unwrap();
    assert!(Arc::ptr_eq(&published, &still_published));
    assert_eq!(still_published.boundary().sequence, 1);
    assert!(matches!(
        journal.committed_snapshot(),
        Err(PersistenceError::WriterFailed)
    ));
    assert!(matches!(
        published.canonical_get_until(b"old", 64, deadline()),
        Err(PersistenceError::WriterFailed)
    ));
    std::fs::remove_dir(root.path().join("manifest.v2.json")).unwrap();
    std::fs::rename(
        root.path().join("retained-original-manifest"),
        root.path().join("manifest.v2.json"),
    )
    .unwrap();
    assert!(matches!(
        journal.shutdown(Duration::from_secs(5)),
        Err(PersistenceError::WriterFailed)
    ));
    drop(journal);
    let mut recovered = open(root.path());
    assert_eq!(view(&recovered).boundary().sequence, 1);
    stop(&mut recovered);
}
