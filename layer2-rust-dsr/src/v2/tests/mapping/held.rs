//! Another variant, configuration or seed, and rows that do not restore,
//! refuse to open by default, naming what differs and the settings; the
//! variant that wrote them opens them as they were.
use super::{event, open_store, Engine, DIMENSIONS, VARIANTS};
use crate::v2::learned::seed;
use crate::v2::mapping::grown::{Grown, GrownConfig};
use crate::v2::mapping::sparse::{Sparse, SparseConfig};
use crate::v2::mapping::{Event, Mapping, RowState};
use crate::v2::{effect::Effect, learned::MappingEffect, tests::directory, StoreError};
use mfn_core::v2::{DsrMapping, DsrMappingMismatch};
use serde_json::Value;
use std::path::Path;

/// Learns 0..5, checkpoints, learns 5..9: rows in the checkpoint and the tail.
pub(super) async fn taught(root: &Path, mapping: DsrMapping) -> Value {
    let engine = Engine::fixture(root, mapping).await;
    engine.learn(0..5).await;
    engine.checkpoint_now().await;
    engine.learn(5..9).await;
    let fingerprint = engine.fingerprint().await;
    engine.stop();
    fingerprint
}

#[tokio::test]
async fn the_variant_that_wrote_the_rows_reopens_them_as_they_were() {
    for mapping in VARIANTS {
        let root = directory();
        let learned = taught(root.path(), mapping).await;
        for _ in 0..2 {
            let reopened = Engine::open(root.path(), mapping);
            assert_eq!(reopened.fingerprint().await, learned, "{mapping:?}");
            reopened.stop();
        }
    }
}

pub(super) fn refusal(root: &Path, mapping: DsrMapping) -> String {
    let error = open_store(root, mapping, DsrMappingMismatch::Refuse)
        .err()
        .expect("must not open");
    let StoreError::MappingRefused(message) = &error else {
        panic!("{error:?}");
    };
    assert!(
        message.contains("MFN_DSR_MAPPING_MISMATCH=discard"),
        "{message}"
    );
    assert!(
        message.contains("MFN_DSR_MAPPING set to the variant"),
        "{message}"
    );
    message.clone()
}

#[tokio::test]
async fn another_variant_is_refused_by_default_naming_both() {
    let root = directory();
    taught(root.path(), DsrMapping::Grown).await;
    let message = refusal(root.path(), DsrMapping::Sparse);
    assert!(message.contains("grown"), "{message}");
    assert!(message.contains("MFN_DSR_MAPPING=sparse"), "{message}");
    let reopened = Engine::open(root.path(), DsrMapping::Grown);
    assert_eq!(reopened.stats().await["mapping"]["events"], 9);
    reopened.stop();
}

/// The rows of one learn by a grown mapping of pool "a"'s seed whose birth
/// likeness threshold is not the default: a store written before a retune.
pub(super) fn retuned_learn() -> Value {
    let mut config = GrownConfig::for_dimensions(DIMENSIONS);
    config.rho_birth = 0.44;
    let mut grown = Grown::new(config, seed("a")).unwrap();
    let all: Vec<Vec<f32>> = serde_json::from_value(event(0)["used"].clone()).unwrap();
    let used: Vec<&[f32]> = all.iter().map(Vec::as_slice).collect();
    let input: Vec<f32> = serde_json::from_value(event(0)["input"].clone()).unwrap();
    grown.learn(&Event {
        input: &input,
        context: &[],
        used: &used,
    });
    let delta = crate::v2::mapping::Delta {
        put: grown.rows(),
        delete: Vec::new(),
    };
    let learn = MappingEffect::new("0".repeat(64), delta);
    let effect = Effect::MappingLearn {
        pool_id: "a".into(),
        learn,
    };
    effect.encode().unwrap()
}

#[tokio::test]
async fn other_parameters_of_the_same_variant_are_refused_naming_them() {
    let root = directory();
    Engine::fixture(root.path(), DsrMapping::Grown).await.stop();
    super::crash::append_unapplied(root.path(), retuned_learn());
    let message = refusal(root.path(), DsrMapping::Grown);
    assert!(message.contains("parameters"), "{message}");
}

#[tokio::test]
async fn unusable_rows_refuse_every_open_until_discarded() {
    let root = directory();
    Engine::fixture(root.path(), DsrMapping::Grown).await.stop();
    super::crash::append_unapplied(root.path(), retuned_learn());
    for _ in 0..2 {
        refusal(root.path(), DsrMapping::Grown);
    }
    let engine = Engine::open_with(root.path(), DsrMapping::Grown, DsrMappingMismatch::Discard);
    assert_eq!(engine.stats().await["mapping"]["mappings"], 0);
    engine.stop();
    Engine::open(root.path(), DsrMapping::Grown).stop();
}

/// Rows of the grown format before a unit was born only from 4 alike
/// inputs (row version 5) refuse every open until discarded.
#[tokio::test]
async fn grown_rows_of_version_5_refuse_every_open_until_discarded() {
    let root = directory();
    Engine::fixture(root.path(), DsrMapping::Grown).await.stop();
    super::crash::append_unapplied(root.path(), older_learn(DsrMapping::Grown, 5));
    for _ in 0..2 {
        let message = refusal(root.path(), DsrMapping::Grown);
        assert!(message.contains("older format"), "{message}");
    }
    let engine = Engine::open_with(root.path(), DsrMapping::Grown, DsrMappingMismatch::Discard);
    assert_eq!(engine.stats().await["mapping"]["mappings"], 0);
    engine.stop();
    Engine::open(root.path(), DsrMapping::Grown).stop();
}

/// One learn's rows of `mapping` whose header says row version `older`:
/// rows written before what is published was required to rest on enough
/// inputs that each shaped it, which may hold a vector resting on one
/// input.
fn older_learn(mapping: DsrMapping, older: u16) -> Value {
    let dimensions = DIMENSIONS;
    let mut put = match mapping {
        DsrMapping::Grown => Grown::new(GrownConfig::for_dimensions(dimensions), seed("a"))
            .unwrap()
            .rows(),
        DsrMapping::Sparse => Sparse::new(SparseConfig::for_dimensions(dimensions), seed("a"))
            .unwrap()
            .rows(),
        DsrMapping::Linear | DsrMapping::Mlp => {
            unreachable!("the experimental arms have no legacy rows")
        }
    };
    put[0].1[8..10].copy_from_slice(&older.to_le_bytes());
    let delta = crate::v2::mapping::Delta {
        put,
        delete: Vec::new(),
    };
    let learn = MappingEffect::new("0".repeat(64), delta);
    let effect = Effect::MappingLearn {
        pool_id: "a".into(),
        learn,
    };
    effect.encode().unwrap()
}

#[tokio::test]
async fn rows_of_an_older_format_are_refused_naming_it() {
    let older = [
        (DsrMapping::Grown, 2),
        (DsrMapping::Grown, 3),
        (DsrMapping::Grown, 4),
        (DsrMapping::Grown, 5),
        (DsrMapping::Grown, 6),
        (DsrMapping::Sparse, 2),
        (DsrMapping::Sparse, 3),
    ];
    for (mapping, version) in older {
        let root = directory();
        Engine::fixture(root.path(), mapping).await.stop();
        super::crash::append_unapplied(root.path(), older_learn(mapping, version));
        let message = refusal(root.path(), mapping);
        let named = message.contains("older format");
        assert!(named, "{mapping:?} row version {version}: {message}");
    }
}
