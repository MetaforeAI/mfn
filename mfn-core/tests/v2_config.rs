use mfn_core::v2::RuntimeConfig;
use std::collections::BTreeMap;

fn environment() -> BTreeMap<String, String> {
    ["MFN_DATA_DIR", "MFN_RUNTIME_DIR", "MFN_AUTH_TOKEN_FILE"]
        .into_iter()
        .map(|key| (key.into(), format!("/tmp/{key}")))
        .collect()
}

#[test]
fn explicit_configuration_defaults_to_local_private_namespaces() {
    let config = RuntimeConfig::parse(&environment()).unwrap();
    assert!(config.api_bind.is_loopback());
    assert_eq!(config.api_port, 8080);
    assert!(config.cors_origins.is_empty());
    assert_ne!(
        config.layer_data_dir(1).unwrap(),
        config.layer_data_dir(5).unwrap()
    );
    assert!(config
        .layer_socket_path(5)
        .unwrap()
        .ends_with("layer5.sock"));
    assert!(config.layer_socket_path(6).is_err());
    assert_eq!(
        config.control_checkpoint_deadline,
        mfn_core::v2::DEFAULT_CONTROL_CHECKPOINT_DEADLINE
    );
}

#[test]
fn control_checkpoint_deadline_is_bounded_seconds() {
    let key = mfn_core::v2::CONTROL_CHECKPOINT_DEADLINE_KEY;
    let mut values = environment();
    values.insert(key.into(), "45".into());
    assert_eq!(
        RuntimeConfig::parse(&values)
            .unwrap()
            .control_checkpoint_deadline,
        std::time::Duration::from_secs(45)
    );
    for value in ["0", "3601", "-1", "1.5", "", "300s"] {
        values.insert(key.into(), value.into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{key}={value:?}");
    }
}

#[test]
fn required_unsafe_or_unknown_configuration_fails_closed() {
    assert!(RuntimeConfig::parse(&BTreeMap::new()).is_err());
    for (key, value) in [
        ("MFN_DATA_DIR", "relative"),
        ("MFN_RUNTIME_DIR", "/tmp/../private"),
        ("MFN_API_PORT", "0"),
        ("MFN_API_PORT", "65536"),
        ("MFN_API_BIND", "0.0.0.0"),
        ("MFN_API_BIND", "192.0.2.1"),
        ("MFN_CONTAINER_NETWORK", "yes"),
        ("MFN_SOCKET_PATH", "/tmp/old.sock"),
    ] {
        let mut values = environment();
        values.insert(key.into(), value.into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{key}={value}");
    }
}

#[test]
fn docker_requires_explicit_internal_wildcard_binding() {
    let mut values = environment();
    values.insert("MFN_API_BIND".into(), "0.0.0.0".into());
    values.insert("MFN_CONTAINER_NETWORK".into(), "true".into());
    assert!(RuntimeConfig::parse(&values)
        .unwrap()
        .api_bind
        .is_unspecified());
}

#[test]
fn cors_never_falls_back_to_permissive_on_bad_input() {
    for origin in [
        "*",
        "garbage",
        "ftp://example.com",
        "https://example.com/path",
        "https://user@example.com",
        "https://example.com?query",
        "https://",
        "https://example.com\0",
        "https://example.com,",
    ] {
        let mut values = environment();
        values.insert("MFN_CORS_ORIGINS".into(), origin.into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{origin:?}");
    }
    let mut values = environment();
    values.insert(
        "MFN_CORS_ORIGINS".into(),
        "http://localhost:3000,https://example.com".into(),
    );
    assert_eq!(RuntimeConfig::parse(&values).unwrap().cors_origins.len(), 2);
}

#[test]
fn optional_embedders_file_is_absent_by_default_and_clean_absolute_when_set() {
    assert!(RuntimeConfig::parse(&environment())
        .unwrap()
        .embedders_file
        .is_none());
    let mut values = environment();
    values.insert(
        "MFN_EMBEDDERS_FILE".into(),
        "/etc/mfn/embedders.json".into(),
    );
    assert_eq!(
        RuntimeConfig::parse(&values).unwrap().embedders_file,
        Some("/etc/mfn/embedders.json".into())
    );
    for path in ["", "relative.json", "/etc/../embedders.json"] {
        values.insert("MFN_EMBEDDERS_FILE".into(), path.into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{path:?}");
    }
}

#[test]
fn removed_layer_routing_settings_are_refused_as_unknown() {
    for key in ["MFN_VECTOR_RECALL", "MFN_RECALL_STACK", "MFN_DSR_RECORDS"] {
        for value in ["layer1", "layer2", "layered", "channels", "owned", "unread"] {
            let mut values = environment();
            values.insert(key.into(), value.into());
            let error = RuntimeConfig::parse(&values).unwrap_err().to_string();
            assert!(
                error.contains("unsupported MFN environment variable"),
                "{key}={value}: {error}"
            );
        }
    }
}

#[test]
fn dsr_mapping_defaults_to_grown_and_accepts_only_the_named_variants() {
    use mfn_core::v2::{DsrMapping, DSR_MAPPING_KEY};
    assert_eq!(DSR_MAPPING_KEY, "MFN_DSR_MAPPING");
    let config = RuntimeConfig::parse(&environment()).unwrap();
    assert_eq!(config.dsr_mapping, DsrMapping::Grown);
    let mut values = environment();
    for (text, choice) in [
        ("grown", DsrMapping::Grown),
        ("sparse", DsrMapping::Sparse),
        ("linear", DsrMapping::Linear),
        ("mlp", DsrMapping::Mlp),
    ] {
        values.insert(DSR_MAPPING_KEY.into(), text.into());
        assert_eq!(RuntimeConfig::parse(&values).unwrap().dsr_mapping, choice);
    }
    for text in [
        "", "off", "Off", "GROWN", "on", "dense", "grown ", "1", "true",
    ] {
        values.insert(DSR_MAPPING_KEY.into(), text.into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{text:?}");
    }
}

#[test]
fn dsr_mapping_mismatch_defaults_to_refuse_and_accepts_discard_with_every_variant() {
    use mfn_core::v2::{DsrMappingMismatch, DSR_MAPPING_KEY, DSR_MAPPING_MISMATCH_KEY};
    assert_eq!(DSR_MAPPING_MISMATCH_KEY, "MFN_DSR_MAPPING_MISMATCH");
    let config = RuntimeConfig::parse(&environment()).unwrap();
    assert_eq!(config.dsr_mapping_mismatch, DsrMappingMismatch::Refuse);
    let mut values = environment();
    values.insert(DSR_MAPPING_MISMATCH_KEY.into(), "refuse".into());
    let parsed = RuntimeConfig::parse(&values).unwrap();
    assert_eq!(parsed.dsr_mapping_mismatch, DsrMappingMismatch::Refuse);
    values.insert(DSR_MAPPING_MISMATCH_KEY.into(), "discard".into());
    let parsed = RuntimeConfig::parse(&values).unwrap();
    assert_eq!(parsed.dsr_mapping_mismatch, DsrMappingMismatch::Discard);
    for mapping in ["grown", "sparse", "linear", "mlp"] {
        values.insert(DSR_MAPPING_KEY.into(), mapping.into());
        let parsed = RuntimeConfig::parse(&values).unwrap();
        assert_eq!(parsed.dsr_mapping_mismatch, DsrMappingMismatch::Discard);
    }
    for text in ["", "Discard", "REFUSE", "drop", "reset", "discard ", "1"] {
        values.insert(DSR_MAPPING_MISMATCH_KEY.into(), text.into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{text:?}");
    }
}
