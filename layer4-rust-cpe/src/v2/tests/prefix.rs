use super::*;

#[tokio::test]
async fn competing_prefix_continuations_survive_checkpoint_and_deletion() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 6).await;
    let t = epoch();
    for round in 0..2 {
        arrive(&store, &format!("c{round}"), &[1, 2, 3], &[], t).await;
        arrive(&store, &format!("d{round}"), &[1, 2, 4], &[], t).await;
        arrive(&store, &format!("x{round}"), &[5, 2, 6], &[], t).await;
    }
    arrive(&store, "query", &[1, 2], &[], t).await;
    let before = activate(&store, Some("query"), &[(2, 1.0)], t + SECOND);
    assert_eq!(successors(&before), [3, 4]);
    assert_eq!(before.successors[0].evidence_count, 2);
    assert_eq!(before.successors[0].prefix, 2);
    assert_eq!(before.backoff, None);
    store.checkpoint().unwrap();
    stop(&mut store);
    let mut store = open(root.path());
    assert_eq!(
        activate(&store, Some("query"), &[(2, 1.0)], t + SECOND),
        before
    );
    forget(&store, 3).await;
    assert_eq!(
        successors(&activate(&store, Some("query"), &[(2, 1.0)], t + SECOND)),
        [4]
    );
    assert_consistent(&store);
    stop(&mut store);
}

#[tokio::test]
async fn longest_supported_prefix_wins_and_singleton_backs_off() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 20).await;
    let t = epoch();
    for round in 0..2 {
        let s = format!("full{round}");
        arrive(&store, &s, &[1, 2, 3, 4], &[], t).await;
        arrive(&store, &s, &[5], &[4], t + SECOND).await;
        arrive(&store, &format!("short{round}"), &[8, 3, 4, 6], &[], t).await;
    }
    arrive(&store, "query", &[1, 2, 3, 4], &[], t).await;
    let deep = activate(&store, Some("query"), &[(4, 1.0)], t);
    assert_eq!(successors(&deep), [5]);
    assert_eq!(deep.successors[0].prefix, 4);
    assert_eq!(deep.backoff, None);
    arrive(&store, "once", &[9, 4, 7], &[], t).await;
    arrive(&store, "backoff", &[9, 4], &[], t).await;
    let actual = activate(&store, Some("backoff"), &[(4, 1.0)], t);
    assert_eq!(successors(&actual), [6, 5, 7]);
    assert_eq!(actual.successors[0].prefix, 1);
    assert_eq!(actual.backoff.as_deref(), Some("insufficient_support"));
    stop(&mut store);
}

#[tokio::test]
async fn due_uses_query_occurrence_even_after_foreign_reuse_and_restart() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 2).await;
    let t = epoch();
    arrive(&store, "history", &[1], &[], t).await;
    arrive(&store, "history", &[2], &[1], t + 10 * SECOND).await;
    arrive(&store, "query", &[1], &[], t + 20 * SECOND).await;
    arrive(&store, "foreign", &[1], &[], t + 100 * SECOND).await;
    let before = activate(&store, Some("query"), &[(1, 1.0)], t + 30 * SECOND);
    assert!(before.successors[0].due);
    assert_eq!(before.successors[0].score, 2.0 / 3.0);
    assert_eq!(before.successors[0].support_total, 1.0 / 3.0);
    assert_eq!(before.successors[0].timing, 2.0);
    assert_eq!(before.backoff.as_deref(), Some("no_context"));
    store.checkpoint().unwrap();
    stop(&mut store);
    let mut store = open(root.path());
    assert_eq!(
        activate(&store, Some("query"), &[(1, 1.0)], t + 30 * SECOND),
        before
    );
    stop(&mut store);
}

#[tokio::test]
async fn fresh_id_similarity_prefix_disambiguates_and_backs_off() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 30).await;
    let t = epoch();
    arrive(&store, "s1", &[11, 21, 31], &[], t).await;
    arrive(&store, "s2", &[12, 22, 32], &[], t).await;
    arrive(&store, "s3", &[41, 23, 51], &[], t).await;
    arrive(&store, "s4", &[42, 24, 52], &[], t).await;
    let active = &[(21, 0.9), (22, 0.8), (23, 1.0), (24, 1.0)];
    let matched =
        activate_with_context(&store, Some("q"), active, &[&[(11, 0.9), (12, 0.7)][..]], t);
    assert_eq!(successors(&matched), [31, 32]);
    assert_eq!(matched.backoff, None);
    let first = &matched.successors[0];
    assert_eq!((first.prefix, first.timing), (2, 1.0));
    assert_eq!(first.support_total, 0.9 * 0.9 * (1.0 / 3.0));
    assert_eq!(first.score, first.support_total);
    assert_eq!(matched.successors[1].prefix, 2);
    let singleton = activate_with_context(&store, Some("q"), active, &[&[(11, 0.9)][..]], t);
    assert_eq!(singleton.backoff.as_deref(), Some("insufficient_support"));
    assert!(singleton.successors.iter().all(|s| s.prefix == 1));
    assert_eq!(successors(&singleton), [51, 52, 31, 32]);
    stop(&mut store);
}

#[tokio::test]
async fn two_step_similarity_context_multiplies_weights_and_backs_off_a_level() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 30).await;
    let t = epoch();
    arrive(&store, "s1", &[10, 20, 30, 40], &[], t).await;
    arrive(&store, "s2", &[11, 21, 31, 41], &[], t).await;
    arrive(&store, "s3", &[99, 22, 32, 42], &[], t).await;
    let active = &[(30, 0.8), (31, 0.8), (32, 1.0)];
    let pos0: &[(u64, f64)] = &[(20, 0.75), (21, 0.5)];
    let deep = activate_with_context(
        &store,
        Some("q"),
        active,
        &[pos0, &[(10, 0.5), (11, 0.5)][..]],
        t,
    );
    assert_eq!(successors(&deep), [40, 41]);
    assert_eq!(
        (deep.successors[0].prefix, deep.backoff.as_deref()),
        (3, None)
    );
    assert_eq!(
        deep.successors[0].support_total,
        0.8 * (0.75 * 0.5) * (1.0 / 3.0)
    );
    let shorter = activate_with_context(&store, Some("q"), active, &[pos0, &[(10, 0.5)][..]], t);
    assert_eq!(successors(&shorter), [40, 41]);
    assert_eq!(shorter.successors[0].prefix, 2);
    assert_eq!(shorter.backoff.as_deref(), Some("insufficient_support"));
    stop(&mut store);
}

#[tokio::test]
async fn supported_prefix_filtered_by_session_context_backs_off_to_pool() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 20).await;
    let t = epoch();
    for round in 0..2 {
        arrive(&store, &format!("h{round}"), &[1, 2, 3], &[], t).await;
    }
    for round in 0..3 {
        arrive(&store, &format!("e{round}"), &[2, 5], &[], t).await;
    }
    arrive(&store, "q", &[3], &[], t).await;
    arrive(&store, "q", &[1, 2], &[3], t + SECOND).await;
    let result = activate(&store, Some("q"), &[(1, 1.0), (2, 1.0)], t + 2 * SECOND);
    assert_eq!(successors(&result), [5]);
    assert_eq!(result.successors[0].prefix, 1);
    assert_eq!(result.successors[0].support_total, 0.6 * 0.6);
    assert_eq!(result.backoff.as_deref(), Some("insufficient_support"));
    stop(&mut store);
}
