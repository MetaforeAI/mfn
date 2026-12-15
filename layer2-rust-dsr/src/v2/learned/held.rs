//! Mapping rows a store holds but does not use.
//!
//! Recovery never fails on a pool's mapping rows the configured mapping
//! cannot use: rows of another variant, configuration or seed, or rows that
//! do not restore, are held (kept on disk, nothing in memory, nothing
//! charged) and skipped until the recovery ends. A journalled discard of the
//! pool clears what is held. The store then refuses to open, or discards,
//! as `MFN_DSR_MAPPING_MISMATCH` says.
use super::{variant_name, Learned, PoolMapping};
use crate::v2::mapping::{rows::SetupPart, MappingError};
use crate::v2::state::State;
use crate::v2::{Result, StoreError};
use mfn_core::v2::DsrMapping;
use std::collections::BTreeSet;

/// Why a pool's stored mapping rows are not in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::v2) enum Held {
    /// Written by another variant.
    Variant(DsrMapping),
    /// The same variant with other parameters, or another pool's seed.
    Setup(SetupPart),
    /// The same variant's rows of an older row version.
    Older,
    /// Rows that do not restore.
    Unrestorable,
}

impl Held {
    fn describe(self) -> String {
        match self {
            Self::Variant(stored) => format!("written by the {} variant", variant_name(stored)),
            Self::Setup(SetupPart::Parameters) => {
                "written by the same variant with other parameters".into()
            }
            Self::Setup(SetupPart::Seed) => "written for another pool's seed".into(),
            Self::Older => "written by an older format of this layer".into(),
            Self::Unrestorable => "rows that do not restore".into(),
        }
    }
}

/// What a header row refused by `template` with `error` amounts to.
pub(super) fn classify(template: &Learned, header: &[u8], error: MappingError) -> Held {
    match error {
        MappingError::SetupMismatch => template
            .header_differs(header)
            .ok()
            .flatten()
            .map_or(Held::Unrestorable, Held::Setup),
        MappingError::BadMagic => {
            Learned::header_variant(header).map_or(Held::Unrestorable, Held::Variant)
        }
        MappingError::UnsupportedVersion(_) => Held::Older,
        _ => Held::Unrestorable,
    }
}

/// The refusal to open: how many pools, what differs, and the two settings
/// that open the store. Names no pool.
pub(in crate::v2) fn refusal(configured: DsrMapping, held: &[(String, Held)]) -> StoreError {
    let kinds: BTreeSet<String> = held.iter().map(|(_, why)| why.describe()).collect();
    let kinds: Vec<String> = kinds.into_iter().collect();
    StoreError::MappingRefused(format!(
        "layer 2 holds a learned mapping that MFN_DSR_MAPPING={} cannot use in {} pool(s): {}; \
         refusing to open. MFN_DSR_MAPPING_MISMATCH=discard discards that learned state; \
         MFN_DSR_MAPPING set to the variant and parameters that wrote it keeps it",
        variant_name(configured),
        held.len(),
        kinds.join("; ")
    ))
}

impl State {
    /// Holds the pool's stored mapping for `why`: its installed or partly
    /// restored mapping is dropped and, if it was charged, its charge
    /// released; later rows of the pool are skipped.
    pub(in crate::v2) fn hold(&mut self, pool: &str, why: Held) {
        let restoring = self.restoring.remove(pool).is_some();
        let charge = if restoring {
            0
        } else {
            self.mapping_charge(pool)
        };
        self.hold_released(pool, why, charge);
    }

    /// As `hold`, for a mapping already taken out whose `charge` is still
    /// counted.
    pub(in crate::v2) fn hold_released(&mut self, pool: &str, why: Held, charge: usize) {
        if let Some(found) = self.pools.get_mut(pool) {
            found.mapping = None;
            found.bytes -= charge;
            found.held = Some(why);
            self.bytes -= charge;
        }
    }
}

impl State {
    /// Every pool whose stored mapping is held, and why.
    pub(in crate::v2) fn held(&self) -> Vec<(String, Held)> {
        let held = self.pools.iter();
        held.filter_map(|(name, pool)| pool.held.map(|why| (name.clone(), why)))
            .collect()
    }

    /// A discard, live or replayed: the pool's mapping and anything held go,
    /// its charge is released and its unit ids start a new generation.
    /// Returns the dropped mapping, freed by the caller outside the locks,
    /// and whether there was anything to drop.
    pub(in crate::v2) fn discard_mapping(&mut self, pool: &str) -> (Option<PoolMapping>, bool) {
        let charge = self.mapping_charge(pool);
        let Some(found) = self.pools.get_mut(pool) else {
            return (None, false);
        };
        found.generation = found.generation.saturating_add(1);
        let held = found.held.take().is_some();
        found.bytes -= charge;
        self.bytes -= charge;
        let dropped = found.mapping.take();
        let any = held || dropped.as_ref().is_some_and(|mapping| mapping.events > 0);
        (dropped, any)
    }

    /// Replays one journalled discard of an existing pool.
    pub(in crate::v2) fn replay_discard(&mut self, pool: &str) -> Result<()> {
        if !self.pools.contains_key(pool) {
            return Err(StoreError::InvalidRecord);
        }
        self.discard_mapping(pool);
        Ok(())
    }
}
