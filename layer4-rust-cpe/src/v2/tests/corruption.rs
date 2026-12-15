//! What a store refuses to open: format 1 (label observations, retired) with a clear
//! error, and malformed format 2 effects as corruption. The files are left as found.
use super::*;
use crate::v2::{checkpoint_keys, effect::Effect, experience::Experience, StoreError};
use mfn_core::v2::ReceiptIdentity;
use mfn_persistence::{Journal, JournalConfig, PersistenceError};
use serde_json::{json, Value};

fn journal(root: &std::path::Path) -> Journal {
    let config = JournalConfig {
        owner: "layer4".into(),
        ..Default::default()
    };
    Journal::open(root, config, |_| Ok(())).unwrap().0
}

/// A journal holding a format 2 pool, then the effect `make` builds from its origin.
fn written(root: &std::path::Path, make: impl FnOnce(ReceiptIdentity) -> Value) {
    let mut journal = journal(root);
    let pool = PoolPut {
        vector_space: None,
        capacity: 10,
    };
    let effect = Effect::PoolPut {
        pool_id: "a".into(),
        descriptor: pool.resolve(4).unwrap(),
    }
    .encode()
    .unwrap();
    journal
        .admit(OperationId::new(), &effect, effect.clone(), |_| {})
        .unwrap();
    let operation = OperationId::new();
    let origin = journal.next_identity_until(operation, deadline()).unwrap();
    let effect = make(origin);
    journal
        .admit(operation, &effect, effect.clone(), |_| {})
        .unwrap();
    journal.shutdown(Duration::from_secs(5)).unwrap();
}

fn experienced(origin: ReceiptIdentity) -> Value {
    let experience = Experience {
        session: session("s"),
        occurred_at_us: 1,
        arrived: ids(&[1, 2]),
        follows: None,
        receipt: origin,
    };
    Effect::Experienced {
        pool_id: "a".into(),
        experience: std::sync::Arc::new(experience),
    }
    .encode()
    .unwrap()
}

#[test]
fn a_format_1_store_refuses_to_open_and_is_left_untouched() {
    let root = directory();
    written(
        root.path(),
        |_| json!({"format_version": 1, "kind": "pool_delete", "pool_id": "a"}),
    );
    let path = root.path().join("journal.v2");
    let before = std::fs::read(&path).unwrap();
    let error = CpeStore::open(root.path(), Default::default())
        .err()
        .unwrap();
    assert!(matches!(
        error,
        StoreError::Persistence(PersistenceError::LegacyStorage)
    ));
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert!(matches!(
        Effect::decode(&json!({"format_version": 1, "kind": "pool_delete", "pool_id": "a"})),
        Err(StoreError::RetiredFormat)
    ));
}

#[tokio::test]
async fn a_format_1_checkpoint_row_refuses_to_open() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let legacy = json!({"format_version": 1, "kind": "pool_put", "pool_id": "b",
        "descriptor": PoolPut { vector_space: None, capacity: 1 }.resolve(4).unwrap()});
    let bytes = serde_json::to_vec(&legacy).unwrap();
    store
        .journal
        .checkpoint_until(root.path(), deadline(), |txn, event| {
            txn.put(&checkpoint_keys::pool("b"), &bytes)?;
            crate::v2::checkpoint::apply(txn, event, deadline())
        })
        .unwrap();
    stop(&mut store);
    assert!(matches!(
        CpeStore::open(root.path(), Default::default())
            .err()
            .unwrap(),
        StoreError::Persistence(PersistenceError::LegacyStorage)
    ));
}

#[test]
fn malformed_format_2_effects_are_refused_as_corruption() {
    type Corrupt = fn(&mut Value, ReceiptIdentity);
    let cases: [(&str, Corrupt); 6] = [
        ("missing version", |e, _| {
            e.as_object_mut().unwrap().remove("format_version");
        }),
        ("unknown version", |e, _| e["format_version"] = json!(3)),
        ("content", |e, _| {
            e["experience"]["content"] = json!("label")
        }),
        ("false origin", |e, _| {
            e["experience"]["receipt"]["operation_id"] = json!(OperationId::new())
        }),
        ("repeated arrival", |e, _| {
            e["experience"]["arrived"] = json!(["1", "1"])
        }),
        ("canonical row", |e, origin| {
            *e = Effect::Pointer {
                pool_id: "a".into(),
                source: id(1),
                target: id(2),
                position: 1,
                receipt: origin,
            }
            .encode()
            .unwrap()
        }),
    ];
    for (name, corrupt) in cases {
        let root = directory();
        written(root.path(), |origin| {
            let mut effect = experienced(origin);
            corrupt(&mut effect, origin);
            effect
        });
        let result = CpeStore::open(root.path(), Default::default());
        assert!(
            matches!(
                result,
                Err(StoreError::Persistence(PersistenceError::Corrupt(_)))
            ),
            "{name}"
        );
    }
}
