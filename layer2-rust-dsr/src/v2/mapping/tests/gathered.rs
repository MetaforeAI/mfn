//! How a grown unit is born and what an event teaches.
//!
//! A unit is born only from inputs that agree: an input no unit covers
//! waits, in memory only, among the last uncovered inputs; a unit is born
//! at the mean of at least `PUBLISH_AFTER` distinct waiting inputs alike to
//! the newest, and is published at once. Copies of one input are one input.
//! What waits is never in the rows, the saved state or any read, and a
//! restart drops it. At the unit bound a birth is refused (no unit idle
//! long enough) and its inputs keep waiting.
//!
//! An event relates its input to every used item, wherever it lies, except
//! the input itself again.
use super::{member, DIMENSIONS};
use crate::v2::mapping::grown::{Grown, GrownConfig};
use crate::v2::mapping::provisional::PUBLISH_AFTER;
use crate::v2::mapping::rows::RowState;
use crate::v2::mapping::{Codes, Event, Mapping, Stream};

fn grown_with(max_units: usize) -> Grown {
    let config = GrownConfig {
        max_units,
        ..GrownConfig::for_dimensions(DIMENSIONS)
    };
    Grown::new(config, 7).expect("a valid configuration")
}

fn axis(index: usize) -> Vec<f32> {
    (0..DIMENSIONS)
        .map(|d| f32::from(u8::from(d == index)))
        .collect()
}

fn alone(mapping: &mut Grown, input: &[f32]) {
    mapping.learn(&Event {
        input,
        context: &[],
        used: &[],
    });
}

/// One member of each of `concepts`' axes per round, `rounds` times.
fn rounds(mapping: &mut Grown, concepts: &[usize], rounds: usize, stream: &mut Stream) {
    for _ in 0..rounds {
        for &concept in concepts {
            alone(mapping, &member(&axis(concept), stream));
        }
    }
}

#[test]
fn a_unit_is_born_only_once_four_distinct_alike_inputs_wait() {
    let mut stream = Stream::new(71, 71);
    let mut mapping = grown_with(256);
    rounds(&mut mapping, &[0, 1, 2], PUBLISH_AFTER - 1, &mut stream);
    let grain = mapping.grain();
    assert_eq!(
        (grain.live, grain.published),
        (0, 0),
        "three members of each concept found nothing, live or published"
    );
    rounds(&mut mapping, &[0, 1, 2], 2, &mut stream);
    let grain = mapping.grain();
    assert_eq!(grain.live, 3, "one unit per concept once enough wait");
    assert_eq!(grain.published, 3, "a unit is born published");
}

#[test]
fn copies_of_one_input_found_no_unit() {
    let mut stream = Stream::new(72, 72);
    let mut mapping = grown_with(256);
    rounds(&mut mapping, &[1, 2], 6, &mut stream);
    let before = mapping.grain();
    let one = member(&axis(0), &mut stream);
    for _ in 0..12 {
        alone(&mut mapping, &one);
    }
    let after = mapping.grain();
    assert_eq!(after.live, before.live, "twelve copies are one input");
}

#[test]
fn what_waits_is_never_saved_or_read_and_a_restart_drops_it() {
    let mut stream = Stream::new(73, 73);
    let mut mapping = grown_with(256);
    rounds(&mut mapping, &[1, 2], 6, &mut stream);
    let waiting: Vec<Vec<f32>> = (0..PUBLISH_AFTER - 1)
        .map(|_| member(&axis(0), &mut stream))
        .collect();
    let units = mapping.grain().live;
    let saved = mapping.save();
    let rows = mapping.rows();
    waiting.iter().for_each(|x| alone(&mut mapping, x));
    assert_eq!(mapping.grain().live, units, "three waiting found nothing");
    assert_eq!(mapping.waiting(), PUBLISH_AFTER - 1);
    let restored = Grown::restore(&mapping.save()).expect("restores");
    assert_eq!(restored.save(), mapping.save(), "the saved state is whole");
    assert_eq!(restored.waiting(), 0, "a restart drops what waits");
    assert_eq!(mapping.rows().len(), rows.len(), "no row for what waits");
    let codes = waiting.iter().map(|x| mapping.code(x).expect("valid"));
    let named: Vec<u32> = codes.flatten().map(|(unit, _)| unit).collect();
    let before = Grown::restore(&saved).expect("restores");
    let known: Vec<u32> = (0..64).filter(|&u| before.direction(u).is_some()).collect();
    assert!(
        named.iter().all(|u| known.contains(u)),
        "a read names no new unit"
    );
    let fourth = member(&axis(0), &mut stream);
    let mut kept = mapping.clone();
    alone(&mut kept, &fourth);
    assert_eq!(kept.grain().live, units + 1, "the fourth founds a unit");
    let mut dropped = restored;
    alone(&mut dropped, &fourth);
    assert_eq!(
        dropped.grain().live,
        units,
        "after a restart it waits again"
    );
}

#[test]
fn at_the_bound_a_birth_is_refused_and_its_inputs_keep_waiting() {
    let mut stream = Stream::new(74, 74);
    let mut mapping = grown_with(2);
    rounds(&mut mapping, &[0, 1], 6, &mut stream);
    assert_eq!(mapping.grain().live, 2);
    rounds(&mut mapping, &[0, 1, 2], 6, &mut stream);
    let grain = mapping.grain();
    assert_eq!(
        (grain.live, grain.published),
        (2, 2),
        "never past the bound"
    );
    let restored = Grown::restore(&mapping.save()).expect("restores");
    assert_eq!(restored.save(), mapping.save());
}

/// Two concepts on the same side of the centre (their axes share a
/// direction), taught together, and two far ones taught alone: the pairs
/// learn a connection (an event used to teach only what lay on the other
/// side of the centre from its input).
#[test]
fn alike_partners_taught_together_are_connected() {
    let mut stream = Stream::new(75, 75);
    let mut mapping = grown_with(256);
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let a: Vec<f32> = (0..DIMENSIONS)
        .map(|d| [half, half].get(d).copied().unwrap_or(0.0))
        .collect();
    let b: Vec<f32> = (0..DIMENSIONS)
        .map(|d| [half, 0.0, half].get(d).copied().unwrap_or(0.0))
        .collect();
    for _ in 0..40 {
        let (x, y) = (member(&a, &mut stream), member(&b, &mut stream));
        mapping.learn(&Event {
            input: &y,
            context: &[],
            used: &[x.as_slice()],
        });
        rounds(&mut mapping, &[5, 6], 1, &mut stream);
    }
    let code = |v: &[f32]| mapping.code(v).expect("valid")[0].0;
    let (unit_a, unit_b) = (
        code(&member(&a, &mut stream)),
        code(&member(&b, &mut stream)),
    );
    assert_ne!(unit_a, unit_b, "two concepts, two units");
    let rows = mapping.rows();
    let feed_forward: Vec<&Vec<u8>> = rows
        .iter()
        .filter(|(key, _)| key[0] == 2)
        .map(|(k, _)| k)
        .collect();
    let keyed = |unit: u32| {
        feed_forward
            .iter()
            .any(|key| key[5..9] == unit.to_be_bytes())
    };
    assert!(
        keyed(unit_a) && keyed(unit_b),
        "both ways: {} rows",
        feed_forward.len()
    );
}
