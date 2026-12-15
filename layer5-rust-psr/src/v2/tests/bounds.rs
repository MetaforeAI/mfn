use super::*;
use crate::v2::shape::{CompleteRequest, ObserveRequest};
use serde_json::{json, Value};

fn observe_payload() -> Value {
    json!({
        "occurred_at_us": 1,
        "node_count": 4,
        "edges": [
            {"from": 0, "to": 1, "kind": "then"},
            {"from": 1, "to": 2, "kind": "then"},
            {"from": 2, "to": 3, "kind": "then"},
            {"from": 0, "to": 3, "kind": "together"}
        ],
        "extends": 1
    })
}

fn dense_edges(count: usize) -> Vec<Value> {
    let mut edges = Vec::new();
    for from in 0..12u16 {
        for to in (from + 1)..12u16 {
            edges.push(json!({"from": from, "to": to, "kind": "then"}));
            edges.push(json!({"from": from, "to": to, "kind": "together"}));
            if edges.len() >= count {
                edges.truncate(count);
                return edges;
            }
        }
    }
    edges
}

type Change = fn(&mut Value);

const OBSERVE_REFUSED: [(&str, Change); 19] = [
    ("node_count 0", |p| p["node_count"] = json!(0)),
    ("node_count 1", |p| p["node_count"] = json!(1)),
    ("node_count 13", |p| p["node_count"] = json!(13)),
    ("no edges", |p| p["edges"] = json!([])),
    ("65 edges", |p| {
        p["node_count"] = json!(12);
        p["edges"] = json!(dense_edges(65));
    }),
    ("self edge", |p| {
        p["edges"][0] = json!({"from": 1, "to": 1, "kind": "together"})
    }),
    ("edge past node_count", |p| {
        p["edges"][0] = json!({"from": 0, "to": 4, "kind": "then"})
    }),
    ("unknown kind", |p| p["edges"][0]["kind"] = json!("before")),
    ("unknown field memory_id", |p| p["memory_id"] = json!("41")),
    ("unknown field nodes", |p| {
        p["nodes"] = json!([{"code": [1]}])
    }),
    ("unknown field embedding", |p| p["embedding"] = json!([0.1])),
    ("unknown edge field", |p| p["edges"][0]["weight"] = json!(1)),
    ("missing time", |p| {
        drop(p.as_object_mut().unwrap().remove("occurred_at_us"))
    }),
    ("extends 0", |p| p["extends"] = json!(0)),
    ("extends == node_count", |p| p["extends"] = json!(4)),
    ("extends > node_count", |p| p["extends"] = json!(5)),
    ("negative extends", |p| p["extends"] = json!(-1)),
    ("missing extends", |p| {
        drop(p.as_object_mut().unwrap().remove("extends"))
    }),
    ("missing node_count", |p| {
        drop(p.as_object_mut().unwrap().remove("node_count"))
    }),
];

fn admit(store: &PsrStore, payload: Value) -> bool {
    let Ok(request) = serde_json::from_value::<ObserveRequest>(payload) else {
        return false;
    };
    store
        .admit_observe_until("p", &request, OperationId::new(), deadline())
        .is_ok()
}

#[test]
fn every_observe_field_limit_refuses_and_counts_nothing() {
    let temp = directory();
    let mut store = open(temp.path());
    create(&store, "p");
    for (name, change) in OBSERVE_REFUSED {
        let mut payload = observe_payload();
        change(&mut payload);
        assert!(!admit(&store, payload), "{name} was admitted");
    }
    let mut future = observe_payload();
    future["occurred_at_us"] = json!(mfn_core::current_timestamp() + 301_000_000);
    assert!(!admit(&store, future), "five minutes ahead was admitted");
    assert_eq!(store.stats().observations, 0);
    let mut max_valid = observe_payload();
    max_valid["node_count"] = json!(12);
    max_valid["edges"] = json!(dense_edges(64));
    max_valid["extends"] = json!(11);
    assert!(admit(&store, max_valid), "12 nodes, 64 edges, extends 11");
    let mut reversed_together = observe_payload();
    reversed_together["edges"][3] = json!({"from": 3, "to": 0, "kind": "together"});
    assert!(
        admit(&store, reversed_together),
        "reversed together allowed"
    );
    stop(&mut store);
}

fn complete_payload() -> Value {
    json!({
        "context_count": 3,
        "candidate_count": 2,
        "edges": [
            {"from": 0, "to": 1, "kind": "then"},
            {"from": 1, "to": 2, "kind": "then"},
            {"from": 2, "to": 3, "kind": "then"}
        ],
        "top_k": 4
    })
}

const COMPLETE_REFUSED: [(&str, Change); 10] = [
    ("context_count 0", |p| p["context_count"] = json!(0)),
    ("context_count 9", |p| p["context_count"] = json!(9)),
    ("candidate_count 33", |p| p["candidate_count"] = json!(33)),
    ("65 edges", |p| {
        p["context_count"] = json!(8);
        p["candidate_count"] = json!(4);
        p["edges"] = json!(dense_edges(65));
    }),
    ("edge past total_nodes", |p| {
        p["edges"][0] = json!({"from": 0, "to": 5, "kind": "then"})
    }),
    ("top_k 0", |p| p["top_k"] = json!(0)),
    ("top_k 33", |p| p["top_k"] = json!(33)),
    ("unknown field query", |p| p["query"] = json!("text")),
    ("unknown field nodes", |p| {
        p["nodes"] = json!([{"code": [1]}])
    }),
    ("missing top_k", |p| {
        drop(p.as_object_mut().unwrap().remove("top_k"))
    }),
];

#[test]
fn every_complete_field_limit_refuses_and_zero_candidates_abstains() {
    let temp = directory();
    let mut store = open(temp.path());
    create(&store, "p");
    let read = |payload: Value| {
        serde_json::from_value::<CompleteRequest>(payload)
            .ok()
            .and_then(|request| store.complete_until("p", &request, deadline()).ok())
    };
    for (name, change) in COMPLETE_REFUSED {
        let mut payload = complete_payload();
        change(&mut payload);
        assert!(read(payload).is_none(), "{name} was answered");
    }
    let zero_cands = json!({
        "context_count": 1,
        "candidate_count": 0,
        "edges": [],
        "top_k": 32
    });
    let answer = read(zero_cands).unwrap();
    assert!(answer.completions.is_empty());
    stop(&mut store);
}
