//! The one learning input: what an experience records, and what it refuses.
use super::*;
use crate::v2::StoreError;
use mfn_persistence::PersistenceError;
use serde_json::{json, Value};

#[tokio::test]
async fn an_experience_records_transitions_in_arrival_order_and_counts_what_it_keeps() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1, 2, 3], &[], t).await;
    arrive(&store, "s", &[4], &[9, 3], t + 5 * SECOND).await;
    let stats = store.stats();
    assert_eq!(stats.rows, 4, "one row per arrived memory");
    assert_eq!(
        stats.transitions, 3,
        "1 -> 2, 2 -> 3 and 3 -> 4; 9 is not the last previous"
    );
    assert_eq!(stats.memories, 4, "9 is given but nothing is kept by it");
    assert_eq!(stats.sessions, 1);
    let state = store.state.read();
    let graph = &state.pools["a"].graph;
    let pairs: Vec<_> = graph
        .pool()
        .entries()
        .map(|(&(a, b), stats)| (a.get(), b.get(), stats.n, stats.sum_interval_us))
        .collect();
    assert_eq!(
        pairs,
        [(1, 2, 1, 0), (2, 3, 1, 0), (3, 4, 1, 5 * SECOND as u128)]
    );
    drop(state);
    assert_consistent(&store);
    stop(&mut store);
}

#[tokio::test]
async fn a_previous_memory_never_seen_is_kept_and_its_transition_has_no_interval() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    arrive(&store, "s", &[2], &[7], epoch()).await;
    assert_eq!(store.stats().memories, 2, "the owner starts keeping 7");
    let state = store.state.read();
    let stats = state.pools["a"].graph.pool().targets(id(7)).next().unwrap();
    assert_eq!((stats.0.get(), stats.1.n, stats.1.timed), (2, 1, 0));
    drop(state);
    stop(&mut store);
}

#[tokio::test]
async fn an_earlier_memory_with_a_later_own_time_gives_no_interval() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t + 10 * SECOND).await;
    arrive(&store, "s", &[2], &[1], t).await;
    let state = store.state.read();
    let (_, stats) = state.pools["a"].graph.pool().targets(id(1)).next().unwrap();
    assert_eq!((stats.n, stats.timed), (1, 0));
    drop(state);
    stop(&mut store);
}

#[tokio::test]
async fn a_retry_under_the_same_operation_id_applies_nothing_and_a_changed_one_conflicts() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let observe = experience("s", &[1, 2], &[], epoch());
    let operation = OperationId::new();
    let first = store
        .admit_experience("a", &observe, operation, deadline())
        .unwrap();
    let first = commit(&store, first).await;
    let bytes = store.stats().charged_bytes;
    let retry = store
        .admit_experience("a", &observe, operation, deadline())
        .unwrap();
    assert_eq!(retry, first, "the original receipt");
    assert_eq!(store.stats().rows, 2);
    assert_eq!(store.stats().charged_bytes, bytes);
    let changed = experience("s", &[1, 3], &[], epoch());
    assert!(matches!(
        store.admit_experience("a", &changed, operation, deadline()),
        Err(StoreError::Persistence(PersistenceError::Conflict))
    ));
    assert_eq!(store.stats().rows, 2);
    stop(&mut store);
}

fn fired(memory: u64, activation: f64) -> crate::v2::Fired {
    crate::v2::Fired {
        memory_id: id(memory),
        activation,
    }
}

/// One experience breaking each field rule in turn.
fn breaking_each_rule(t: u64) -> Vec<ExperienceObserve> {
    let mut refused = vec![
        experience("s", &[], &[], t),
        experience("s", &[1, 2, 3, 4, 5], &[], t),
        experience("s", &[1, 1], &[], t),
        experience("s", &[1], &[2, 3, 4, 5], t),
        experience("s", &[1], &[1], t),
        experience("s", &[1], &[], mfn_core::current_timestamp() + 301 * SECOND),
    ];
    let many = (2..35).map(|memory| fired(memory, 0.5)).collect();
    let twice = vec![fired(2, 0.5), fired(2, 0.4)];
    for fired_set in [
        vec![fired(1, 0.5)],
        vec![fired(2, 0.0)],
        vec![fired(2, 1.5)],
        twice,
        many,
    ] {
        let mut observe = experience("s", &[1], &[], t);
        observe.fired = fired_set;
        refused.push(observe);
    }
    let mut nameless = experience("s", &[1], &[], t);
    nameless.session.id = String::new();
    refused.push(nameless);
    refused
}

#[tokio::test]
async fn every_field_rule_refuses_before_admission() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 100).await;
    let t = epoch();
    for observe in breaking_each_rule(t) {
        let result = store.admit_experience("a", &observe, OperationId::new(), deadline());
        assert!(
            matches!(result, Err(StoreError::Contract(_))),
            "{observe:?}"
        );
    }
    assert_eq!(store.stats().rows, 0);
    let mut accepted = experience("s", &[1], &[2, 3, 4], t);
    accepted.fired = (5..37).map(|memory| fired(memory, 1.0)).collect();
    let receipt = store
        .admit_experience("a", &accepted, OperationId::new(), deadline())
        .unwrap();
    commit(&store, receipt).await;
    assert_eq!(
        store.stats().memories,
        2,
        "fired memories are validated, not kept"
    );
    stop(&mut store);
}

#[test]
fn unknown_fields_content_nulls_and_missing_fields_are_refused() {
    let base = json!({"occurred_at_us": 1, "session": {"kind": "chat", "id": "s"},
        "arrived": ["41", "42"], "previous": ["40"],
        "fired": [{"memory_id": "17", "activation": 0.81}]});
    assert!(serde_json::from_value::<ExperienceObserve>(base.clone()).is_ok());
    for (field, value) in [
        ("content", json!("a label")),
        ("embedding", json!([0.1])),
        ("labels", json!(["x"])),
    ] {
        let mut payload = base.clone();
        payload[field] = value;
        assert!(
            serde_json::from_value::<ExperienceObserve>(payload).is_err(),
            "{field}"
        );
    }
    let mut fired = base.clone();
    fired["fired"][0]["content"] = json!("x");
    assert!(serde_json::from_value::<ExperienceObserve>(fired).is_err());
    let mut session = base.clone();
    session["session"]["extra"] = json!(1);
    assert!(serde_json::from_value::<ExperienceObserve>(session).is_err());
    for field in ["occurred_at_us", "session", "arrived", "previous", "fired"] {
        let mut missing = base.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<ExperienceObserve>(missing).is_err(),
            "{field}"
        );
        let mut null = base.clone();
        null[field] = Value::Null;
        assert!(
            serde_json::from_value::<ExperienceObserve>(null).is_err(),
            "{field}"
        );
    }
    let mut empty = base.clone();
    empty["previous"] = json!([]);
    empty["fired"] = json!([]);
    assert!(serde_json::from_value::<ExperienceObserve>(empty).is_ok());
}

#[tokio::test]
async fn an_experience_needs_its_pool_and_capacity_bounds_distinct_ids() {
    let root = directory();
    let mut store = open(root.path());
    let observe = experience("s", &[1], &[], epoch());
    assert!(matches!(
        store.admit_experience("a", &observe, OperationId::new(), deadline()),
        Err(StoreError::PoolNotFound)
    ));
    create(&store, "a", 2).await;
    arrive(&store, "s", &[1], &[7], epoch()).await;
    let new_id = experience("s", &[2], &[1], epoch());
    assert!(
        matches!(
            store.admit_experience("a", &new_id, OperationId::new(), deadline()),
            Err(StoreError::Capacity)
        ),
        "a third memory ID does not fit, though a second row would"
    );
    arrive(&store, "s", &[1], &[7, 7], epoch()).await;
    let stats = store.stats();
    assert_eq!(
        (stats.rows, stats.memories),
        (2, 2),
        "a repeated previous ID is accepted"
    );
    let third_row = experience("s", &[7], &[], epoch());
    let admitted = store
        .admit_experience("a", &third_row, OperationId::new(), deadline())
        .unwrap();
    commit(&store, admitted).await;
    assert_eq!((store.stats().rows, store.stats().memories), (3, 2));
    assert!(matches!(
        store.admit_pool_put(
            "a",
            PoolPut {
                vector_space: None,
                capacity: 1
            },
            OperationId::new()
        ),
        Err(StoreError::Capacity)
    ));
    stop(&mut store);
}

fn binding(memory: u64, subject_ids: &[u64]) -> crate::v2::SubjectBinding {
    crate::v2::SubjectBinding {
        memory_id: id(memory),
        subject_ids: subject_ids.iter().copied().map(id).collect(),
    }
}

#[tokio::test]
async fn subjects_are_validated_accepted_omitted_when_empty_and_ignored_for_transitions() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 100).await;
    let t = epoch();
    let base = 1_u64 << 62;
    let mut observe = experience("s", &[1, 2], &[], t);
    assert!(serde_json::to_value(&observe)
        .unwrap()
        .get("subjects")
        .is_none());
    observe.subjects = vec![binding(1, &[base, base + 7])];
    let receipt = store
        .admit_experience("a", &observe, OperationId::new(), deadline())
        .unwrap();
    commit(&store, receipt).await;
    assert_eq!((store.stats().memories, store.stats().transitions), (2, 1));
    let too_many: Vec<u64> = (0..13).map(|n| base + n).collect();
    let bad_cases = [
        vec![binding(99, &[base])],
        vec![binding(1, &[base - 1])],
        vec![binding(1, &too_many)],
        vec![binding(1, &[base, base])],
        vec![binding(1, &[base]), binding(1, &[base + 1])],
    ];
    for subjects in bad_cases {
        let mut bad = experience("s", &[1], &[], t + SECOND);
        bad.subjects = subjects;
        assert!(matches!(
            store.admit_experience("a", &bad, OperationId::new(), deadline()),
            Err(StoreError::Contract(_))
        ));
    }
    let unknown = json!({
        "occurred_at_us": t, "session": {"kind": "chat", "id": "s"},
        "arrived": ["1"], "previous": [], "fired": [],
        "subjects": [{"memory_id": "1", "subject_ids": [base.to_string()], "label": "bad"}]
    });
    assert!(serde_json::from_value::<ExperienceObserve>(unknown).is_err());
    stop(&mut store);
}
