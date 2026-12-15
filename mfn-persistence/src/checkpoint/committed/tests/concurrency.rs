use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[tokio::test]
async fn metadata_getter_does_not_wait_for_writer_catalog_or_state_guards() {
    let root = directory();
    let journal = open(root.path());
    put(&journal, "full", "retained").await;
    journal.checkpoint(root.path(), apply).unwrap();
    let expected = view(&journal);
    let journal = Arc::new(journal);
    let reader = Arc::clone(&journal);
    let (send, receive) = std::sync::mpsc::channel();
    let disk = journal.disk.lock().unwrap();
    let catalog = journal.catalog.lock().unwrap();
    let state = journal.shared.state.lock().unwrap();
    let task = std::thread::spawn(move || send.send(reader.committed_snapshot()).unwrap());
    let result = receive.recv_timeout(Duration::from_millis(250));
    drop(state);
    drop(catalog);
    drop(disk);
    task.join().unwrap();
    assert!(Arc::ptr_eq(&expected, &result.unwrap().unwrap().unwrap()));
    let mut journal = Arc::try_unwrap(journal).ok().unwrap();
    stop(&mut journal);
}

#[tokio::test]
async fn concurrent_getters_observe_only_complete_published_snapshots() {
    let root = directory();
    let journal = Arc::new(open(root.path()));
    put(&journal, "full", "one").await;
    journal.checkpoint(root.path(), apply).unwrap();
    let running = Arc::new(AtomicBool::new(true));
    let reader = Arc::clone(&journal);
    let keep = Arc::clone(&running);
    let (ready, started) = std::sync::mpsc::channel();
    let task = std::thread::spawn(move || {
        ready.send(()).unwrap();
        while keep.load(Ordering::Acquire) {
            let snapshot = view(&reader);
            let value = snapshot
                .canonical_get_until(b"full", 16, deadline())
                .unwrap()
                .unwrap();
            assert!(value == b"one" || value == b"two");
            assert!(snapshot.boundary().sequence == 1 || snapshot.boundary().sequence == 2);
        }
    });
    started.recv_timeout(Duration::from_secs(1)).unwrap();
    put(&journal, "full", "two").await;
    journal.checkpoint(root.path(), apply).unwrap();
    running.store(false, Ordering::Release);
    task.join().unwrap();
    let mut journal = Arc::try_unwrap(journal).ok().unwrap();
    stop(&mut journal);
}

#[tokio::test]
async fn getter_and_existing_handle_report_storage_failure_without_returning_absence() {
    let root = directory();
    let mut journal = open(root.path());
    journal.checkpoint(root.path(), apply).unwrap();
    let snapshot = view(&journal);
    journal.storage_failed.store(true, Ordering::Release);
    assert!(matches!(
        journal.committed_snapshot(),
        Err(PersistenceError::WriterFailed)
    ));
    assert!(matches!(
        snapshot.canonical_get_until(b"absent", 16, deadline()),
        Err(PersistenceError::WriterFailed)
    ));
    journal.storage_failed.store(false, Ordering::Release);
    stop(&mut journal);
}
