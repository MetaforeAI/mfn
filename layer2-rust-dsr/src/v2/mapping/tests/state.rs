//! Saved state: save -> restore -> save is byte-identical, a restored mapping
//! activates identically, the same seed and events give the same bytes, and
//! damaged states are refused.
use super::{bits, grown, sparse, vector, Events};
use crate::v2::mapping::{Mapping, MappingError, Stream};

pub(super) fn round_trip<M: Mapping>(mut mapping: M) {
    Events::new(200, 1).teach(&mut mapping);
    let saved = mapping.save();
    let restored = M::restore(&saved).expect("a saved state restores");
    assert_eq!(
        restored.save(),
        saved,
        "save -> restore -> save must be identical"
    );
    let mut stream = Stream::new(9, 9);
    let (input, item) = (vector(&mut stream), vector(&mut stream));
    let context = [item.as_slice()];
    let before = mapping.activate(&input, &context);
    let after = restored.activate(&input, &context);
    assert_eq!(bits(before.values()), bits(after.values()));
}

#[test]
fn grown_round_trips_exactly() {
    round_trip(grown());
}

#[test]
fn sparse_round_trips_exactly() {
    round_trip(sparse());
}

pub(super) fn deterministic<M: Mapping>(make: impl Fn() -> M) {
    let (mut first, mut second) = (make(), make());
    Events::new(300, 2).teach(&mut first);
    Events::new(300, 2).teach(&mut second);
    assert_eq!(
        first.save(),
        second.save(),
        "same seed and events, same bytes"
    );
    let mut other = make();
    Events::new(300, 3).teach(&mut other);
    assert_ne!(
        first.save(),
        other.save(),
        "other events must change the state"
    );
}

#[test]
fn grown_is_deterministic() {
    deterministic(grown);
}

#[test]
fn sparse_is_deterministic() {
    deterministic(sparse);
}

#[test]
fn sparse_seed_shapes_the_fresh_state() {
    let config = crate::v2::mapping::sparse::SparseConfig::for_dimensions(16);
    let one = crate::v2::mapping::sparse::Sparse::new(config, 1).unwrap();
    let two = crate::v2::mapping::sparse::Sparse::new(config, 2).unwrap();
    assert_ne!(one.save(), two.save());
}

fn refuses_damage<M: Mapping + std::fmt::Debug>(mut mapping: M) {
    Events::new(50, 4).teach(&mut mapping);
    let saved = mapping.save();
    let truncated = M::restore(&saved[..saved.len() - 1]).unwrap_err();
    assert!(matches!(
        truncated,
        MappingError::Truncated | MappingError::Corrupt(_)
    ));
    let mut foreign = saved.clone();
    foreign[0] ^= 1;
    assert_eq!(M::restore(&foreign).unwrap_err(), MappingError::BadMagic);
    let mut longer = saved.clone();
    longer.push(0);
    assert!(matches!(
        M::restore(&longer).unwrap_err(),
        MappingError::Corrupt(_)
    ));
    let mut version = saved;
    version[8] = 99;
    assert!(matches!(
        M::restore(&version).unwrap_err(),
        MappingError::UnsupportedVersion(_)
    ));
}

#[test]
fn grown_refuses_damaged_states() {
    refuses_damage(grown());
}

#[test]
fn sparse_refuses_damaged_states() {
    refuses_damage(sparse());
}

/// Hex SHA-256 of a mapping's saved state after fixed events.
fn saved_digest<M: Mapping>(mut mapping: M) -> String {
    use sha2::{Digest, Sha256};
    Events::new(80, 5).teach(&mut mapping);
    let digest = Sha256::digest(mapping.save());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The saved format and what learning writes are pinned. Both digests were
/// taken again when the saved state became the published state only
/// (grown version 5, sparse version 2: `provisional`), again when an event
/// stopped teaching the used items on the input's own side of the centre
/// (and, for grown, began teaching both ways), again when an input had to
/// hold a share to count (grown version 6, sparse version 3), and again
/// when repeats and copies of an input began to count once and nothing near
/// one recent input to be published (grown 7, sparse 4), and again when a
/// grown unit began to be born only from 4 alike inputs, an event to relate
/// its input to every used item but the input itself, and the seeded events
/// to be members of concepts (grown 8), when near copies of one waiting input
/// began to wait once and an input or context item no unit covers to teach and
/// decay nothing (grown 8 still), and when feed-forward rows gained saturating
/// support counts (grown 9): the same events.
#[test]
fn saved_states_are_byte_identical_to_the_pinned_format() {
    let digests = (saved_digest(grown()), saved_digest(sparse()));
    let pinned = (
        "201cb40dda49a11f72960c281604f851c3c1a6d9460c59790feff808410f6a72",
        "d2b4cecbb63ac24ad4d233fec5cc9acf82dcf4fdd49a5e58653c017438e1927a",
    );
    assert_eq!((digests.0.as_str(), digests.1.as_str()), pinned);
}
