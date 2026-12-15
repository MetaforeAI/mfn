//! The runtime hands layer 2's store both mapping settings it parsed.
use super::config;
use crate::v2::runtime::server::store_config;
use mfn_core::v2::{DsrMapping, DsrMappingMismatch};

#[test]
fn the_store_gets_the_mapping_and_what_to_do_with_a_mismatch() {
    let root = tempfile::tempdir().unwrap();
    let mut runtime = config(root.path());
    let defaults = store_config(&runtime);
    assert_eq!(
        (defaults.mapping, defaults.mapping_mismatch),
        (DsrMapping::Grown, DsrMappingMismatch::Refuse)
    );
    runtime.dsr_mapping = DsrMapping::Sparse;
    runtime.dsr_mapping_mismatch = DsrMappingMismatch::Discard;
    let chosen = store_config(&runtime);
    assert_eq!(
        (chosen.mapping, chosen.mapping_mismatch),
        (DsrMapping::Sparse, DsrMappingMismatch::Discard)
    );
    assert_eq!(chosen.engine_root, Some(runtime.data_dir.clone()));
}
