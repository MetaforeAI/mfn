//! A process killed while it builds a checkpoint leaves its marked candidate;
//! the next open removes it. A marker of a published checkpoint only loses the
//! marker, and a checkpoint file without a marker is never deleted.
use super::{open, stop, submit};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn candidates(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("checkpoint-"))
        .collect();
    names.sort();
    names
}

#[test]
fn a_kill_during_a_checkpoint_build_leaves_no_candidate_behind() {
    let _isolation = super::serial();
    let directory = super::tempdir();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::checkpoint_kill::checkpoint_kill_child",
            "--nocapture",
        ])
        .env("MFN_CHECKPOINT_CHILD_DIR", directory.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !directory.path().join("building").exists() {
        assert!(child.try_wait().unwrap().is_none(), "child exited");
        assert!(Instant::now() < deadline, "child never reached the build");
        std::thread::sleep(Duration::from_millis(5));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let left = candidates(directory.path());
    assert!(
        left.iter().any(|name| name.ends_with(".mdb.candidate")),
        "{left:?}"
    );
    let mut journal = open(directory.path());
    journal.checkpoint(directory.path(), |_, _| Ok(())).unwrap();
    stop(&mut journal);
    drop(journal);
    let after = candidates(directory.path());
    assert!(
        left.iter().all(|name| !after.contains(name)),
        "the killed build's files remain: {left:?} {after:?}"
    );
    assert_eq!(after.len(), 1, "only the published checkpoint: {after:?}");
}

#[test]
fn a_published_marker_keeps_its_checkpoint_and_an_unmarked_file_is_never_deleted() {
    let directory = super::tempdir();
    let path = directory.path();
    let mut journal = open(path);
    submit(&journal, "stored");
    let published = journal.checkpoint(path, |_, _| Ok(())).unwrap();
    stop(&mut journal);
    drop(journal);
    let name = published.body.snapshot.unwrap().file.path;
    let marker = path.join(format!("{name}.candidate"));
    std::fs::write(&marker, b"").unwrap();
    let unknown = path.join(format!("checkpoint-{}.mdb", uuid::Uuid::new_v4()));
    std::fs::write(&unknown, b"not ours to judge").unwrap();
    let mut journal = open(path);
    stop(&mut journal);
    assert!(
        path.join(&name).exists(),
        "the published checkpoint was removed"
    );
    assert!(!marker.exists(), "the published checkpoint kept its marker");
    assert!(unknown.exists(), "an unmarked file was deleted");
}

#[tokio::test]
async fn checkpoint_kill_child() {
    let _isolation = super::serial_async().await;
    let Ok(path) = std::env::var("MFN_CHECKPOINT_CHILD_DIR") else {
        return;
    };
    let path = Path::new(&path);
    let journal = open(path);
    let receipt = submit(&journal, "stored");
    journal
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
    let _ = journal.checkpoint(path, |_, _| {
        std::fs::write(path.join("building"), b"1").unwrap();
        loop {
            std::thread::park();
        }
    });
}
