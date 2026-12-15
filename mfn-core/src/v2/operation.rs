use serde::Deserialize;
use std::{collections::BTreeMap, sync::OnceLock};

use super::{ContractError, Result};

/// Capability metadata generated from the single checked-in operation registry.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub layers: Vec<u8>,
    pub mutation: bool,
    pub pool: bool,
    /// Served on the public route. Every other registered operation is the coordinator's
    /// own send to a layer (docs/contracts/v2-stack.md, rule 7).
    pub public: bool,
}

/// Coordinator-only operator calls outside the native registry that the public route serves.
const PUBLIC_COORDINATOR_ONLY: [&str; 1] = ["operator.resolve"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    version: u8,
    operations: BTreeMap<String, Operation>,
}

pub fn operations() -> &'static BTreeMap<String, Operation> {
    static REGISTRY: OnceLock<BTreeMap<String, Operation>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let registry: Registry =
            serde_json::from_str(include_str!("../../../docs/contracts/v2-operations.json"))
                .expect("checked-in operation registry must be valid");
        assert_eq!(registry.version, 2);
        registry.operations
    })
}

impl Operation {
    pub fn lookup(name: &str) -> Result<&'static Self> {
        operations()
            .get(name)
            .ok_or(ContractError::UnknownOperation)
    }

    /// Whether the public route serves `name`: the registry's public operations and the
    /// coordinator's operator calls. The one definition of the public surface.
    #[must_use]
    pub fn is_public(name: &str) -> bool {
        PUBLIC_COORDINATOR_ONLY.contains(&name)
            || operations().get(name).is_some_and(|found| found.public)
    }

    pub fn validate_layer(&self, layer: u8) -> Result<()> {
        self.layers
            .contains(&layer)
            .then_some(())
            .ok_or(ContractError::UnsupportedOperation)
    }
}
