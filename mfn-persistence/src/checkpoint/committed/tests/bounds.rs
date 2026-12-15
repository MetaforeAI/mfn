use super::*;

#[tokio::test]
async fn zero_length_values_are_distinct_from_absence_and_maximum_keys_are_indexed() {
    let root = directory();
    let mut journal = open(root.path());
    put(&journal, "empty-value", "").await;
    let key = "k".repeat(511);
    put(&journal, &key, "v").await;
    journal.checkpoint(root.path(), apply).unwrap();
    let snapshot = view(&journal);
    assert_eq!(
        snapshot
            .canonical_get_until(b"empty-value", 0, deadline())
            .unwrap(),
        Some(Vec::new())
    );
    assert_eq!(
        snapshot
            .canonical_get_until(b"missing", 0, deadline())
            .unwrap(),
        None
    );
    assert_eq!(
        snapshot
            .canonical_get_until(key.as_bytes(), 1, deadline())
            .unwrap(),
        Some(b"v".to_vec())
    );
    stop(&mut journal);
}

#[tokio::test]
async fn large_single_row_copies_in_full_only_within_the_callers_exact_bound() {
    let root = directory();
    let mut journal = open(root.path());
    let content = "x".repeat(mfn_core::v2::MAX_FRAME_BYTES - 4096);
    put(&journal, "large", &content).await;
    journal.checkpoint(root.path(), apply).unwrap();
    let snapshot = view(&journal);
    assert!(matches!(
        snapshot.canonical_get_until(b"large", content.len() - 1, deadline()),
        Err(PersistenceError::Capacity)
    ));
    let loaded = snapshot
        .canonical_get_until(b"large", content.len(), deadline())
        .unwrap()
        .unwrap();
    assert_eq!(loaded, content.as_bytes());
    stop(&mut journal);
}
