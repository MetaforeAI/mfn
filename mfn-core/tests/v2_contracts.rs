use mfn_core::v2::*;
use serde_json::json;

#[test]
fn memory_ids_are_positive_canonical_strings_without_precision_loss() {
    let id = MemoryId::new(u64::MAX).unwrap();
    assert_eq!(
        serde_json::to_string(&id).unwrap(),
        "\"18446744073709551615\""
    );
    for invalid in ["0", "01", "+1", "18446744073709551616"] {
        assert!(serde_json::from_value::<MemoryId>(json!(invalid)).is_err());
    }
    assert!(serde_json::from_value::<MemoryId>(json!(1)).is_err());
}

#[test]
fn pool_names_cannot_escape_their_namespace() {
    for invalid in ["", "../other", "/tmp/pool", "UPPER", "a/b", "a.b", "_pool"] {
        assert!(validate_pool_id(invalid).is_err(), "{invalid}");
    }
    assert!(validate_pool_id(&"a".repeat(65)).is_err());
    for valid in ["default", "my-pool_2", "7"] {
        validate_pool_id(valid).unwrap();
    }
}

#[test]
fn registry_has_five_layers_and_no_synthesis_alias() {
    let ping = Operation::lookup("ping").unwrap();
    for layer in 1..=5 {
        ping.validate_layer(layer).unwrap();
    }
    assert!(ping.validate_layer(6).is_err());
    assert!(Operation::lookup("Synthesize").is_err());
    assert!(Operation::lookup("memory.put")
        .unwrap()
        .validate_layer(5)
        .is_err());
    for removed in [
        "memory.get",
        "memory.search",
        "memory.list",
        "pattern.put",
        "pattern.search",
        "context.observe",
        "association.put",
    ] {
        assert!(Operation::lookup(removed).is_err(), "{removed}");
    }
}

/// docs/contracts/v2-stack.md rule 7: one input, one output; nothing public reaches a layer.
#[test]
fn the_public_surface_is_the_one_interface_and_its_operator_calls() {
    let public: Vec<_> = operations()
        .iter()
        .filter(|(_, operation)| operation.public)
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        public,
        [
            "admin.checkpoint.pin",
            "admin.checkpoint.release",
            "admin.distribution.status",
            "admin.embedders.reload",
            "admin.flush",
            "admin.pause_writes",
            "admin.peers.reload",
            "admin.resume_writes",
            "admin.snapshot",
            "admin.tls.reload",
            "health.get",
            "memory.delete",
            "operation.get",
            "ping",
            "pool.delete",
            "pool.get",
            "pool.list",
            "pool.put",
            "stats.get",
            "turn.ingest",
            "turn.recall",
        ]
    );
    for internal in [
        "memory.put",
        "memory.peek",
        "internal.mapping.learn",
        "no.such.operation",
    ] {
        assert!(!Operation::is_public(internal), "{internal}");
    }
    assert!(Operation::is_public("operator.resolve"));
    assert!(Operation::is_public("turn.recall"));
}

#[test]
fn operation_ids_have_bounded_retry_lifetimes() {
    let id = OperationId::new();
    let issued = id.issued_at_us().unwrap();
    id.validate_at(issued).unwrap();
    id.validate_at(issued + OPERATION_WINDOW_US).unwrap();
    assert_eq!(
        id.validate_at(issued + OPERATION_WINDOW_US + 1),
        Err(ContractError::ExpiredOperation)
    );
    assert_eq!(
        id.validate_at(issued.saturating_sub(300_000_001)),
        Err(ContractError::FutureOperation)
    );
    assert!(OperationId::parse("550e8400-e29b-41d4-a716-446655440000").is_err());
}

#[test]
fn caller_vectors_must_match_their_space_and_be_finite_nonzero() {
    let space = VectorSpace {
        id: "caller-model".into(),
        dimensions: 2,
        mode: VectorMode::Caller,
    };
    space.validate_vector("caller-model", &[3.0, 4.0]).unwrap();
    for vector in [
        vec![0.0, 0.0],
        vec![1.0],
        vec![f32::NAN, 1.0],
        vec![f32::INFINITY, 1.0],
    ] {
        assert!(space.validate_vector("caller-model", &vector).is_err());
    }
    assert!(space.validate_vector("other-model", &[1.0, 1.0]).is_err());
    // f64 norm accumulation avoids rejecting finite large f32 coordinates.
    space
        .validate_vector("caller-model", &[f32::MAX, f32::MAX])
        .unwrap();
}

#[test]
fn retention_keeps_pinned_records_and_expires_at_the_deadline() {
    let forever = Retention::default();
    assert!(!forever.expired_at(u64::MAX));
    let pin = Retention {
        pinned: true,
        expires_at_us: None,
    };
    pin.validate().unwrap();
    assert!(!pin.expired_at(u64::MAX));
    assert!(Retention {
        pinned: true,
        expires_at_us: Some(5)
    }
    .validate()
    .is_err());
    let ttl = Retention {
        pinned: false,
        expires_at_us: Some(5),
    };
    assert!(!ttl.expired_at(4));
    assert!(ttl.expired_at(5));
}

#[test]
fn operation_ids_reject_wrong_uuid_variant_and_noncanonical_forms() {
    for invalid in [
        "0199dab0-0000-7000-0000-000000000001",
        "0199dab0000070008000000000000001",
        "urn:uuid:0199dab0-0000-7000-8000-000000000001",
    ] {
        assert!(OperationId::parse(invalid).is_err());
        assert!(serde_json::from_value::<OperationId>(json!(invalid)).is_err());
    }
    let upper = "0199DAB0-0000-7000-8000-000000000001";
    OperationId::parse(upper).unwrap();
    serde_json::from_value::<OperationId>(json!(upper)).unwrap();
}
