use super::*;
use crate::v2::{
    shape::{AttachSig, ContextSig, ShapeKey},
    StoreError,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use mfn_persistence::{Journal, JournalConfig, PersistenceError};
use serde_json::{json, Value};

type Change = fn(&mut Value);

fn journal_of(path: &std::path::Path, effects: &[Value]) -> Vec<u8> {
    let config = JournalConfig {
        owner: "layer5".into(),
        ..Default::default()
    };
    let (mut journal, _) = Journal::open(path, config, |_| Ok(())).unwrap();
    for effect in effects {
        journal
            .admit(OperationId::new(), effect, effect.clone(), |_| {})
            .unwrap();
    }
    journal.shutdown(Duration::from_secs(5)).unwrap();
    std::fs::read(path.join("journal.v2")).unwrap()
}

fn pool_effect(format: u64) -> Value {
    let descriptor = pool(16).resolve(5).unwrap();
    json!({
        "format_version": format,
        "kind": "pool_put",
        "pool_id": "a",
        "descriptor": descriptor,
        "budget_bytes": crate::v2::DEFAULT_POOL_BUDGET
    })
}

fn observe_effect(change: impl FnOnce(&mut Value)) -> Value {
    let mut effect = json!({
        "format_version": 5,
        "kind": "shape_observe",
        "pool_id": "a",
        "occurred_at_us": 5,
        "node_count": 2,
        "edges": [{"from": 0, "to": 1, "kind": "then"}],
        "extends": 1,
        "evicted": "",
        "dropped": ""
    });
    change(&mut effect);
    effect
}

fn legacy_stores() -> [(u64, Vec<Value>); 4] {
    let mut f1 = pool_effect(1);
    f1.as_object_mut().unwrap().remove("budget_bytes");
    let f2 = json!({
        "format_version": 2, "kind": "shape_observe", "pool_id": "a",
        "occurred_at_us": 5, "nodes": [[1], [2]],
        "edges": [{"from": 0, "to": 1, "kind": "then"}],
        "evicted": [], "dropped": []
    });
    let f3 = json!({
        "format_version": 3, "kind": "shape_observe", "pool_id": "a",
        "occurred_at_us": 5, "nodes": [[1], [2]],
        "edges": [{"from": 0, "to": 1, "kind": "then"}],
        "extends": 1, "evicted": [], "dropped": []
    });
    let f4 = json!({
        "format_version": 4, "kind": "shape_observe", "pool_id": "a",
        "occurred_at_us": 5, "nodes": [[1], [2]],
        "edges": [{"from": 0, "to": 1, "kind": "then"}],
        "extends": 1, "evicted": "", "dropped": ""
    });
    [
        (1, vec![f1]),
        (2, vec![pool_effect(2), f2]),
        (3, vec![pool_effect(3), f3]),
        (4, vec![pool_effect(4), f4]),
    ]
}

#[test]
fn formats_1_through_4_refuse_to_open_and_preserve_disk_state() {
    for (format, effects) in legacy_stores() {
        let temp = directory();
        let before = journal_of(temp.path(), &effects);
        let Err(error) = PsrStore::open(temp.path(), StoreConfig::default()) else {
            panic!("legacy format {format} store opened");
        };
        assert!(
            matches!(
                error,
                StoreError::Persistence(PersistenceError::LegacyStorage)
            ),
            "format {format}: {error}"
        );
        assert_eq!(
            std::fs::read(temp.path().join("journal.v2")).unwrap(),
            before
        );
        let row = json!({"format_version": format, "kind": "pool", "pool_id": "a"});
        let decoded = crate::v2::rows::Row::decode(row.to_string().as_bytes());
        assert!(
            matches!(decoded, Err(StoreError::Legacy)),
            "format {format}"
        );
    }
}

#[test]
fn corrupt_format_5_observations_are_refused_and_preserved() {
    let unknown_victim = STANDARD.encode(
        ShapeKey {
            context: ContextSig::checked(2, 1).unwrap(),
            attach: AttachSig::checked(1, 2).unwrap(),
        }
        .key(),
    );
    let ctx1_b64 = STANDARD.encode(ContextSig::checked(1, 0).unwrap().key());
    let cases: [(&str, Change); 10] = [
        ("unknown field", |e| e["memory_id"] = json!("41")),
        ("legacy nodes field", |e| e["nodes"] = json!([[1], [2]])),
        ("self edge", |e| {
            e["edges"][0] = json!({"from": 1, "to": 1, "kind": "then"})
        }),
        ("node_count 1", |e| e["node_count"] = json!(1)),
        ("truncated victim", |e| e["evicted"] = json!("AQAAAQ==")),
        ("unknown format 6", |e| e["format_version"] = json!(6)),
        ("missing extends", |e| {
            drop(e.as_object_mut().unwrap().remove("extends"))
        }),
        ("extends 0", |e| e["extends"] = json!(0)),
        ("extends == node_count", |e| e["extends"] = json!(2)),
        ("unpadded base64", |e| e["evicted"] = json!("AQAAAAA")),
    ];
    for (name, change) in cases {
        refused_as_corrupt(name, &[pool_effect(5), observe_effect(change)]);
    }
    refused_as_corrupt(
        "unknown victim",
        &[
            pool_effect(5),
            observe_effect(|e| e["evicted"] = json!(unknown_victim)),
        ],
    );
    refused_as_corrupt(
        "dropped non-empty context",
        &[
            pool_effect(5),
            observe_effect(|e| e["dropped"] = json!(ctx1_b64)),
        ],
    );
}

fn eviction_sequence(attaches: &[u16], drop_ctx: bool) -> Vec<Value> {
    let ctx1 = ContextSig::checked(1, 0).unwrap();
    let evicted: Vec<u8> = attaches
        .iter()
        .flat_map(|&bits| {
            ShapeKey {
                context: ctx1,
                attach: AttachSig::checked(bits, 1).unwrap(),
            }
            .key()
        })
        .collect();
    let dropped = if drop_ctx {
        ctx1.key().to_vec()
    } else {
        Vec::new()
    };
    let evict_obs = observe_effect(|e| {
        e["node_count"] = json!(3);
        e["edges"] = json!([
            {"from": 0, "to": 1, "kind": "then"},
            {"from": 1, "to": 2, "kind": "then"}
        ]);
        e["evicted"] = json!(STANDARD.encode(evicted));
        e["dropped"] = json!(STANDARD.encode(dropped));
    });
    vec![
        pool_effect(5),
        observe_effect(|_| {}),
        observe_effect(|e| e["edges"] = json!([{"from": 0, "to": 1, "kind": "together"}])),
        evict_obs,
    ]
}

fn refused_as_corrupt(name: &str, effects: &[Value]) {
    let temp = directory();
    let before = journal_of(temp.path(), effects);
    let opened = PsrStore::open(temp.path(), StoreConfig::default());
    assert!(
        matches!(
            opened,
            Err(StoreError::Persistence(PersistenceError::Corrupt(_)))
        ),
        "{name}: {:?}",
        opened.map(|(store, _)| store.stats())
    );
    assert_eq!(
        std::fs::read(temp.path().join("journal.v2")).unwrap(),
        before,
        "{name}: journal modified"
    );
}

#[test]
fn duplicate_victim_refused_and_honest_eviction_checkpoints_identically() {
    refused_as_corrupt("dup, dropped", &eviction_sequence(&[1, 1], true));
    refused_as_corrupt("dup, kept", &eviction_sequence(&[1, 1], false));
    let temp = directory();
    journal_of(temp.path(), &eviction_sequence(&[1, 4], true));
    let (mut store, _) = PsrStore::open(temp.path(), StoreConfig::default()).unwrap();
    let before = store.stats();
    assert_eq!((before.shapes, before.evicted), (1, 2));
    store.checkpoint().unwrap();
    stop(&mut store);
    drop(store);
    let mut store = open(temp.path());
    assert_eq!(store.stats(), before);
    stop(&mut store);
}
