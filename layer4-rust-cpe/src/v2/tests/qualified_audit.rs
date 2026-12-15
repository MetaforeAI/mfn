//! Explicit red-baseline cases, not ignored failures disguised as acceptance.
use super::*;
use serde_json::{json, Value};

fn report(case: &str, actual: Value, expected: Value, passed: bool) {
    println!(
        "MFN_AUDIT {}",
        json!({"case": case, "actual": actual,
        "expected": expected, "passed": passed})
    );
    assert!(passed, "approved-plan counterexample: {case}");
}

#[tokio::test]
async fn qualified_audit_prefix_disambiguates_shared_tail() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 100).await;
    let t = epoch();
    for round in 0..4 {
        arrive(&store, &format!("ab-{round}"), &[1, 2, 3], &[], t).await;
        arrive(&store, &format!("xb-{round}"), &[4, 2, 5], &[], t).await;
    }
    arrive(&store, "query", &[1, 2], &[], t + SECOND).await;
    let actual = successors(&activate(
        &store,
        Some("query"),
        &[(2, 1.0)],
        t + 2 * SECOND,
    ));
    stop(&mut store);
    report(
        "l4-prefix-ambiguity",
        json!(actual),
        json!([3]),
        actual == [3],
    );
}

#[tokio::test]
async fn qualified_audit_other_session_cannot_retime_a_predecessor() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 100).await;
    let t = epoch();
    arrive(&store, "first", &[1], &[], t).await;
    arrive(&store, "other", &[1], &[], t + 100 * SECOND).await;
    arrive(&store, "first", &[2], &[1], t + 10 * SECOND).await;
    let actual = {
        let state = store.state.read();
        let (_, stats) = state.pools["a"].graph.pool().targets(id(1)).next().unwrap();
        (stats.timed, stats.sum_interval_us)
    };
    stop(&mut store);
    let expected = (1, u128::from(10 * SECOND));
    report(
        "l4-occurrence-timing",
        json!(actual),
        json!(expected),
        actual == expected,
    );
}

#[tokio::test]
async fn qualified_audit_repetition_does_not_consume_memory_capacity() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 2).await;
    let t = epoch();
    arrive(&store, "same", &[1, 2], &[], t).await;
    let next = experience("same", &[1, 2], &[], t + SECOND);
    let admission = store.admit_experience("a", &next, OperationId::new(), deadline());
    let passed = admission.is_ok();
    let actual = format!("{admission:?}");
    if let Ok(receipt) = admission {
        commit(&store, receipt).await;
    }
    stop(&mut store);
    report(
        "l4-repeated-capacity",
        json!(actual),
        json!("admitted"),
        passed,
    );
}
