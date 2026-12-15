//! `internal.experience.observe`: the one learning input (docs/contracts/v2-stack.md).
//! The payload is validated here; what layer 4 keeps of it is an `Experience`: the
//! session, the time, the arrived memory IDs in order, and the memory the first of
//! them follows with the interval since that memory's own time.
use super::{Result, StoreError};
use mfn_core::v2::{
    payload::{TurnSession, MAX_SUBJECTS, SUBJECT_RANGE_START},
    ContractError, MemoryId, ReceiptIdentity,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(super) const OPERATION: &str = "internal.experience.observe";
const MAX_ARRIVED: usize = 4;
const MAX_PREVIOUS: usize = 3;
const MAX_FIRED: usize = 32;
/// How far ahead of this owner's clock an experience's time may be.
const MAX_AHEAD_US: u64 = 300_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperienceObserve {
    pub occurred_at_us: u64,
    pub session: TurnSession,
    pub arrived: Vec<MemoryId>,
    pub previous: Vec<MemoryId>,
    pub fired: Vec<Fired>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<SubjectBinding>,
}

/// Validated and then not used: layer 3 builds subject hubs from it; layer 4 keeps order only.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubjectBinding {
    pub memory_id: MemoryId,
    pub subject_ids: Vec<MemoryId>,
}

/// Validated and then not used: the payload does not say whether a fired memory was
/// found by its content or delivered by the last recall, so it carries no order.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fired {
    pub memory_id: MemoryId,
    pub activation: f64,
}

/// The memory a row follows, and the interval since that memory's own time: 0
/// inside one experience, absent when its time was never seen or is later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Follow {
    pub memory_id: MemoryId,
    pub interval_us: Option<u64>,
}

/// One admitted experience: the journal effect of `internal.experience.observe`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Experience {
    pub session: TurnSession,
    pub occurred_at_us: u64,
    pub arrived: Vec<MemoryId>,
    pub follows: Option<Follow>,
    pub receipt: ReceiptIdentity,
}

fn invalid<T>(reason: &'static str) -> Result<T> {
    Err(StoreError::Contract(ContractError::Config(reason)))
}

impl ExperienceObserve {
    /// `now_us` is this owner's clock at admission; replay never calls this.
    pub fn validate(&self, now_us: u64) -> Result<()> {
        validate_session(&self.session)?;
        if self.occurred_at_us > now_us.saturating_add(MAX_AHEAD_US) {
            return invalid("experience time is more than 300 s ahead");
        }
        if self.arrived.is_empty() || self.arrived.len() > MAX_ARRIVED {
            return invalid("an experience has 1..=4 arrived memories");
        }
        let arrived = distinct(&self.arrived, "arrived memories are distinct")?;
        if self.previous.len() > MAX_PREVIOUS {
            return invalid("an experience has at most 3 previous memories");
        }
        if self.previous.iter().any(|id| arrived.contains(id)) {
            return invalid("a previous memory is not one that arrived");
        }
        self.validate_fired(&arrived)?;
        self.validate_subjects(&arrived)
    }

    /// The transitions this experience records: one per arrived memory after the
    /// first, and one into the first when a previous memory is given.
    pub fn transitions(&self) -> usize {
        self.arrived.len() - 1 + usize::from(!self.previous.is_empty())
    }
}

impl ExperienceObserve {
    fn validate_subjects(&self, arrived: &BTreeSet<MemoryId>) -> Result<()> {
        if self.subjects.len() > MAX_ARRIVED {
            return invalid("an experience has at most 4 subject bindings");
        }
        let memories: Vec<MemoryId> = self.subjects.iter().map(|s| s.memory_id).collect();
        distinct(&memories, "subject bindings name distinct arrived memories")?;
        for binding in &self.subjects {
            if !arrived.contains(&binding.memory_id) {
                return invalid("a subject binding memory_id is one that arrived");
            }
            if binding.subject_ids.len() > MAX_SUBJECTS {
                return invalid("a memory has at most 12 subjects");
            }
            distinct(&binding.subject_ids, "subject_ids per memory are distinct")?;
            if binding
                .subject_ids
                .iter()
                .any(|id| id.get() < SUBJECT_RANGE_START)
            {
                return invalid("subject_ids are at or above 2^62");
            }
        }
        Ok(())
    }

    fn validate_fired(&self, arrived: &BTreeSet<MemoryId>) -> Result<()> {
        if self.fired.len() > MAX_FIRED {
            return invalid("an experience has at most 32 fired memories");
        }
        let fired: Vec<MemoryId> = self.fired.iter().map(|fired| fired.memory_id).collect();
        distinct(&fired, "fired memories are distinct")?;
        for fired in &self.fired {
            if !(fired.activation > 0.0 && fired.activation <= 1.0) {
                return invalid("a fired activation is in (0, 1]");
            }
            if arrived.contains(&fired.memory_id) {
                return invalid("a fired memory is not one that arrived");
            }
        }
        Ok(())
    }
}

fn distinct(ids: &[MemoryId], reason: &'static str) -> Result<BTreeSet<MemoryId>> {
    let set: BTreeSet<MemoryId> = ids.iter().copied().collect();
    if set.len() != ids.len() {
        return invalid(reason);
    }
    Ok(set)
}

/// The session identifier rule of `turn.ingest`: nonempty, at most 128 bytes, no
/// control characters.
pub(super) fn validate_session(session: &TurnSession) -> Result<()> {
    let id = &session.id;
    if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
        return Err(StoreError::Contract(ContractError::Identifier(
            "bounded nonempty session identifier",
        )));
    }
    Ok(())
}

/// The index key of a session: `<kind>:<id>`. Kinds contain no colon.
pub(super) fn session_key(session: &TurnSession) -> String {
    format!("{}:{}", session.kind.as_str(), session.id)
}

impl Experience {
    pub(super) fn validate(&self) -> Result<()> {
        validate_session(&self.session)?;
        self.receipt.validate()?;
        let arrived: BTreeSet<_> = self.arrived.iter().collect();
        let follows_arrived = self
            .follows
            .is_some_and(|follow| arrived.contains(&follow.memory_id));
        if self.arrived.is_empty()
            || self.arrived.len() > MAX_ARRIVED
            || arrived.len() != self.arrived.len()
            || follows_arrived
        {
            return Err(StoreError::InvalidRecord);
        }
        Ok(())
    }

    /// The memory the arrived memory at `position` follows.
    pub(super) fn follows_at(&self, position: usize) -> Option<Follow> {
        match position {
            0 => self.follows,
            _ => Some(Follow {
                memory_id: self.arrived[position - 1],
                interval_us: Some(0),
            }),
        }
    }
}
