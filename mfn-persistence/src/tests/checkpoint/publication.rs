//! Owned child exits at actual publication boundaries, without running Drop.
use super::{apply, open};
use crate::tests::{stop, submit};
use std::{
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Owned(Child);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn recovery_survives_all_three_rotation_and_snapshot_publication_interruptions() {
    let _isolation = crate::tests::serial();
    for kind in ["rotation", "snapshot"] {
        for stage in ["candidate_synced", "root_replaced", "directory_synced"] {
            interrupted(kind, stage);
        }
    }
}

fn interrupted(kind: &str, stage: &str) {
    let root = crate::tests::tempdir();
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::checkpoint::publication::crash_child",
            "--nocapture",
        ])
        .env("MFN_TEST_CHECKPOINT_CHILD", root.path())
        .env("MFN_TEST_CHECKPOINT_KIND", kind)
        .env("MFN_TEST_CHECKPOINT_STAGE", stage)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut child = Owned(child);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert_eq!(status.code(), Some(86));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "owned child did not reach {kind}/{stage}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let (mut journal, rows, report) = open(root.path());
    assert_eq!(rows["full"]["vector"], serde_json::json!([3.0, 4.0]));
    assert_eq!(rows["full"]["metadata"]["tag"], "retained");
    assert_eq!(report.committed_sequence, 1);
    let published = kind == "snapshot" && stage != "candidate_synced";
    assert_eq!(report.checkpoint_sequence, u64::from(published));
    assert_eq!(report.events_replayed, usize::from(!published));
    stop(&mut journal);
}

#[tokio::test]
async fn crash_child() {
    let Ok(root) = std::env::var("MFN_TEST_CHECKPOINT_CHILD") else {
        return;
    };
    let root = std::path::Path::new(&root);
    let (journal, _, _) = open(root);
    let receipt = submit(&journal, "full");
    journal
        .await_commit(&receipt, Duration::from_secs(5))
        .await
        .unwrap();
    let kind = std::env::var("MFN_TEST_CHECKPOINT_KIND").unwrap();
    let stage = std::env::var("MFN_TEST_CHECKPOINT_STAGE").unwrap();
    std::env::set_var("MFN_TEST_PUBLICATION_CRASH", format!("{kind}:{stage}"));
    journal.checkpoint(root, apply).unwrap();
    panic!("publication crash hook not exercised");
}

pub(crate) fn crash_hook(manifest: &crate::Manifest, stage: &str) {
    let kind = if manifest.body.snapshot.is_some() {
        "snapshot"
    } else {
        "rotation"
    };
    if std::env::var("MFN_TEST_PUBLICATION_CRASH").ok().as_deref()
        == Some(&format!("{kind}:{stage}"))
    {
        std::process::exit(86);
    }
}
