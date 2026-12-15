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
fn non_loopback_bind_fails_closed_without_tls_and_succeeds_with_paired_tls() {
    for bind in ["127.0.0.1", "127.1.2.3", "::1"] {
        let mut values = environment();
        values.insert("MFN_API_BIND".into(), bind.into());
        assert!(RuntimeConfig::parse(&values)
            .unwrap()
            .api_bind
            .is_loopback());
    }
    for bind in ["0.0.0.0", "::", "192.0.2.1", "10.42.0.1"] {
        let mut values = environment();
        values.insert("MFN_API_BIND".into(), bind.into());
        values.insert("MFN_CONTAINER_NETWORK".into(), "true".into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{bind}");
        values.insert("MFN_TLS_CERT_FILE".into(), "/etc/mfn/cert.pem".into());
        values.insert("MFN_TLS_KEY_FILE".into(), "/etc/mfn/key.pem".into());
        let parsed = RuntimeConfig::parse(&values).unwrap();
        assert_eq!(parsed.api_bind.to_string(), bind);
        values.remove("MFN_CONTAINER_NETWORK");
        assert_eq!(
            RuntimeConfig::parse(&values).unwrap().api_bind.to_string(),
            bind
        );
    }
    let mut bad_flag = environment();
    bad_flag.insert("MFN_TLS_CERT_FILE".into(), "/etc/mfn/cert.pem".into());
    bad_flag.insert("MFN_TLS_KEY_FILE".into(), "/etc/mfn/key.pem".into());
    bad_flag.insert("MFN_CONTAINER_NETWORK".into(), "1".into());
    assert!(RuntimeConfig::parse(&bad_flag).is_err());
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

fn peer_environment() -> BTreeMap<String, String> {
    let mut values = environment();
    values.insert("MFN_TLS_CERT_FILE".into(), "/etc/mfn/node.crt".into());
    values.insert("MFN_TLS_KEY_FILE".into(), "/etc/mfn/node.key".into());
    values.insert("MFN_TLS_CA_FILE".into(), "/etc/mfn/ca.crt".into());
    values.insert("MFN_PEERS_FILE".into(), "/etc/mfn/peers.json".into());
    values
}

#[test]
fn topology_mode_defaults_to_standalone_and_enforces_mtls_and_peers() {
    use mfn_core::v2::TopologyMode;
    assert_eq!(
        RuntimeConfig::parse(&environment()).unwrap().topology_mode,
        TopologyMode::Standalone
    );
    for (wire, expected) in [
        ("standalone", TopologyMode::Standalone),
        ("hub", TopologyMode::Hub),
        ("spoke", TopologyMode::Spoke),
        ("peer", TopologyMode::Peer),
    ] {
        assert_eq!(
            serde_json::to_string(&expected).unwrap(),
            format!("\"{wire}\"")
        );
        let mut values = peer_environment();
        values.insert("MFN_TOPOLOGY_MODE".into(), wire.into());
        assert_eq!(
            RuntimeConfig::parse(&values).unwrap().topology_mode,
            expected
        );
    }
    for mode in ["hub", "spoke", "peer"] {
        for required in [
            "MFN_TLS_CERT_FILE",
            "MFN_TLS_KEY_FILE",
            "MFN_TLS_CA_FILE",
            "MFN_PEERS_FILE",
        ] {
            let mut values = peer_environment();
            values.insert("MFN_TOPOLOGY_MODE".into(), mode.into());
            values.remove(required);
            assert!(
                RuntimeConfig::parse(&values).is_err(),
                "{mode} missing {required}"
            );
        }
    }
    for bad in ["", "Standalone", "HUB", "mesh", "peer ", "1"] {
        let mut values = peer_environment();
        values.insert("MFN_TOPOLOGY_MODE".into(), bad.into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{bad:?}");
    }
}

#[test]
fn tls_files_enforce_pairing_crl_ca_dependency_and_clean_absolute_paths() {
    let mut cert_only = environment();
    cert_only.insert("MFN_TLS_CERT_FILE".into(), "/etc/mfn/node.crt".into());
    assert!(RuntimeConfig::parse(&cert_only)
        .unwrap_err()
        .to_string()
        .contains("must be paired"));

    let mut key_only = environment();
    key_only.insert("MFN_TLS_KEY_FILE".into(), "/etc/mfn/node.key".into());
    assert!(RuntimeConfig::parse(&key_only)
        .unwrap_err()
        .to_string()
        .contains("must be paired"));

    let mut crl_only = environment();
    crl_only.insert("MFN_TLS_CRL_FILE".into(), "/etc/mfn/ca.crl".into());
    assert!(RuntimeConfig::parse(&crl_only)
        .unwrap_err()
        .to_string()
        .contains("requires MFN_TLS_CA_FILE"));

    let mut crl_with_ca = environment();
    crl_with_ca.insert("MFN_TLS_CA_FILE".into(), "/etc/mfn/ca.crt".into());
    crl_with_ca.insert("MFN_TLS_CRL_FILE".into(), "/etc/mfn/ca.crl".into());
    assert_eq!(
        RuntimeConfig::parse(&crl_with_ca).unwrap().tls_crl_file,
        Some("/etc/mfn/ca.crl".into())
    );
    for key in [
        "MFN_TLS_CERT_FILE",
        "MFN_TLS_KEY_FILE",
        "MFN_TLS_CA_FILE",
        "MFN_TLS_CRL_FILE",
        "MFN_PEERS_FILE",
    ] {
        for path in ["", "relative.pem", "/etc/../mfn/file.pem"] {
            let mut values = peer_environment();
            values.insert(key.into(), path.into());
            assert!(RuntimeConfig::parse(&values).is_err(), "{key}={path:?}");
        }
    }
}

#[test]
fn peer_max_inflight_defaults_to_eight_and_is_bounded_to_1_through_32() {
    assert_eq!(
        RuntimeConfig::parse(&environment())
            .unwrap()
            .peer_max_inflight,
        8
    );
    let mut values = environment();
    for (text, expected) in [("1", 1), ("8", 8), ("32", 32)] {
        values.insert("MFN_PEER_MAX_INFLIGHT".into(), text.into());
        assert_eq!(
            RuntimeConfig::parse(&values).unwrap().peer_max_inflight,
            expected
        );
    }
    for bad in ["0", "33", "", "-1", "+8", "8 ", "abc"] {
        values.insert("MFN_PEER_MAX_INFLIGHT".into(), bad.into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{bad:?}");
    }
}

#[test]
fn allow_remote_embedders_defaults_to_false_and_requires_strict_boolean() {
    assert!(
        !RuntimeConfig::parse(&environment())
            .unwrap()
            .allow_remote_embedders
    );
    let mut values = environment();
    for (text, expected) in [("false", false), ("true", true)] {
        values.insert("MFN_ALLOW_REMOTE_EMBEDDERS".into(), text.into());
        assert_eq!(
            RuntimeConfig::parse(&values)
                .unwrap()
                .allow_remote_embedders,
            expected
        );
    }
    for bad in ["", "1", "0", "yes", "TRUE", "True", "true "] {
        values.insert("MFN_ALLOW_REMOTE_EMBEDDERS".into(), bad.into());
        assert!(RuntimeConfig::parse(&values).is_err(), "{bad:?}");
    }
}
