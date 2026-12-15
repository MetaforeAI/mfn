//! Deterministic fork/exec descriptor-lifetime regression without unsafe fork.
use super::*;
use std::sync::mpsc;

#[test]
fn completed_shutdown_releases_lock_even_while_inherited_descriptor_exists() {
    let root = tempdir();
    let (send, receive) = mpsc::channel();
    let (mut journal, _) = Journal::open_with_writer(
        root.path(),
        JournalConfig::default(),
        |_| Ok(()),
        move |files, shared| {
            // A duplicated open-file description has exactly the same flock
            // lifetime as a descriptor inherited between fork and exec.
            send.send(files.lock.try_clone().unwrap()).unwrap();
            crate::worker::run(files, &shared);
        },
    )
    .unwrap();
    let inherited = receive.recv().unwrap();
    stop(&mut journal);
    drop(journal);
    let reopened = Journal::open(root.path(), JournalConfig::default(), |_| Ok(()));
    drop(inherited);
    let (mut reopened, _) = reopened.expect("finished writer must release its lock explicitly");
    stop(&mut reopened);
}
