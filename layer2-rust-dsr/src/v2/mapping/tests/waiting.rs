//! The waiting list of a grown mapping and the births it gives: near
//! copies of one input wait once however long apart they come; the list
//! holds at most `RECENT_INPUTS` inputs and one pushed out counts no more;
//! at the unit bound a refused birth leaves its inputs waiting until a slot
//! frees; a born unit is the mean of its founders' placed directions with
//! one win each; and a star of founders (each alike to the newest only)
//! gives a unit that does not cover all of them.
use super::{member, vector, DIMENSIONS};
use crate::v2::mapping::grown::{Grown, GrownConfig};
use crate::v2::mapping::provisional::PUBLISH_AFTER;
use crate::v2::mapping::recent::RECENT_INPUTS;
use crate::v2::mapping::{Codes, Event, Mapping, Stream};

fn grown_with(max_units: usize, idle_events: u64) -> Grown {
    let config = GrownConfig {
        max_units,
        idle_events,
        ..GrownConfig::for_dimensions(DIMENSIONS)
    };
    Grown::new(config, 7).expect("a valid configuration")
}

fn axis(index: usize) -> Vec<f32> {
    (0..DIMENSIONS)
        .map(|d| f32::from(u8::from(d == index)))
        .collect()
}

fn unit_length(mut values: Vec<f32>) -> Vec<f32> {
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter_mut().for_each(|v| *v /= length);
    values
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

/// `base` moved by a little seeded noise: cosine about 0.9976 to it and
/// about 0.995 to another such copy, so within `SAME_INPUT` of both.
fn near_copy(base: &[f32], stream: &mut Stream) -> Vec<f32> {
    let noise = vector(stream);
    unit_length(base.iter().zip(&noise).map(|(b, n)| b + 0.07 * n).collect())
}

#[test]
fn near_copies_of_one_input_wait_once_however_far_apart_they_come() {
    let mut stream = Stream::new(81, 81);
    let mut mapping = grown_with(256, 2_000);
    rounds(&mut mapping, &[0, 1, 2], 6, &mut stream);
    let units = mapping.grain().live;
    assert_eq!(units, 3, "the covered concepts");
    let base = unit_length((0..DIMENSIONS).map(|d| [0.0, 1.0][d % 2]).collect());
    for _ in 0..PUBLISH_AFTER {
        alone(&mut mapping, &near_copy(&base, &mut stream));
        // More distinct covered inputs than the recent list remembers.
        rounds(&mut mapping, &[0, 1, 2], RECENT_INPUTS / 3 + 1, &mut stream);
    }
    assert_eq!(mapping.waiting(), 1, "four near copies are one input");
    rounds(&mut mapping, &[0, 1, 2], RECENT_INPUTS / 3 + 1, &mut stream);
    let grain = mapping.grain();
    assert_eq!(
        (grain.live, grain.published),
        (units, units),
        "no unit from copies of one input, after the last is forgotten too"
    );
    let code = mapping.code(&base).expect("valid");
    let theirs = |unit: &u32| *unit < 3;
    assert!(code.iter().map(|(u, _)| u).all(theirs), "{code:?}");
}

#[test]
fn the_oldest_waiting_input_is_pushed_out_and_counts_no_more() {
    let mut stream = Stream::new(82, 82);
    let mut mapping = grown_with(256, 2_000);
    alone(&mut mapping, &vector(&mut stream));
    let concept = vector(&mut stream);
    let first = member(&concept, &mut stream);
    alone(&mut mapping, &first);
    for index in 0..RECENT_INPUTS - 1 {
        alone(&mut mapping, &axis(index));
    }
    assert_eq!(mapping.waiting(), RECENT_INPUTS, "the list is full");
    alone(&mut mapping, &axis(RECENT_INPUTS - 1));
    assert_eq!(mapping.waiting(), RECENT_INPUTS, "never past its bound");
    for _ in 1..PUBLISH_AFTER {
        alone(&mut mapping, &member(&concept, &mut stream));
    }
    assert_eq!(mapping.grain().live, 0, "the first member was pushed out");
    alone(&mut mapping, &member(&concept, &mut stream));
    assert_eq!(mapping.grain().live, 1, "four members that wait found one");
}

#[test]
fn a_refused_birth_leaves_its_inputs_waiting_until_a_slot_frees() {
    let mut stream = Stream::new(83, 83);
    let mut mapping = grown_with(2, 12);
    rounds(&mut mapping, &[0, 1], 6, &mut stream);
    assert_eq!(mapping.grain().live, 2);
    let before = mapping.waiting();
    rounds(&mut mapping, &[0, 1, 2], 6, &mut stream);
    assert_eq!(mapping.grain().live, 2, "never past the bound");
    assert_eq!(mapping.waiting(), before + 6, "the third concept waits");
    // Only the third concept from here: the two units fire no more and
    // become idle; the next birth retires one of them.
    for _ in 0..13 {
        alone(&mut mapping, &member(&axis(2), &mut stream));
    }
    let grain = mapping.grain();
    assert_eq!((grain.live, grain.published), (2, 2));
    let code = mapping.code(&member(&axis(2), &mut stream)).expect("valid");
    assert!(code.first().is_some_and(|(unit, _)| *unit >= 2), "{code:?}");
}

#[test]
fn a_born_unit_is_the_mean_of_its_founders_with_one_win_each() {
    let mut stream = Stream::new(84, 84);
    let mut mapping = grown_with(256, 2_000);
    alone(&mut mapping, &vector(&mut stream));
    let (concept, other) = (vector(&mut stream), vector(&mut stream));
    let founders: Vec<Vec<f32>> = (0..PUBLISH_AFTER)
        .map(|_| member(&concept, &mut stream))
        .collect();
    for founder in &founders[..PUBLISH_AFTER - 1] {
        alone(&mut mapping, &member(&other, &mut stream));
        alone(&mut mapping, founder);
    }
    assert_eq!(mapping.grain().live, 0, "three of each wait");
    alone(&mut mapping, &founders[PUBLISH_AFTER - 1]);
    let units: Vec<_> = mapping.unit_population().slots.iter().flatten().collect();
    assert_eq!(units.len(), 1, "the concept's unit, not the other's");
    let mut mean = vec![0.0f32; DIMENSIONS];
    for founder in &founders {
        let placed = mapping.placed(founder);
        mean.iter_mut().zip(&placed).for_each(|(m, p)| *m += p);
    }
    let mean = unit_length(mean);
    let gap = (units[0].centre.iter().zip(&mean)).fold(0.0f32, |g, (a, b)| g.max((a - b).abs()));
    assert!(
        gap < 1e-5,
        "the mean of the founders' placed directions: {gap}"
    );
    assert_eq!(units[0].won, PUBLISH_AFTER as u64, "one win per founder");
}

/// Three spokes at right angles to one another and a newest input alike to
/// each of them (raw cosine 0.378, above `gather` once placed) but the
/// spokes not alike to one another: the four found one unit at their mean.
/// What it covers is pinned: the hub, and none of the spokes (their
/// likeness to it is about 0.46, below `rho_birth`).
const SPOKES_COVERED: usize = 0;

#[test]
fn what_a_star_of_founders_covers_is_pinned() {
    let mut stream = Stream::new(85, 85);
    let mut mapping = grown_with(256, 2_000);
    rounds(&mut mapping, &[0, 1, 2], 6, &mut stream);
    let units = mapping.grain().live;
    let spokes: Vec<Vec<f32>> = (10..13).map(axis).collect();
    spokes.iter().for_each(|spoke| alone(&mut mapping, spoke));
    let weight =
        |d: usize| [0.0, 1.0, 2.0][usize::from((10..13).contains(&d)) + 2 * usize::from(d == 20)];
    let hub = unit_length((0..DIMENSIONS).map(weight).collect());
    alone(&mut mapping, &hub);
    assert_eq!(mapping.grain().live, units + 1, "the star founds a unit");
    let likeness: Vec<f32> = (spokes.iter())
        .map(|s| mapping.likeness_to_live(s))
        .collect();
    let covered = likeness.iter().filter(|&&rho| rho >= 0.5).count();
    assert_eq!(covered, SPOKES_COVERED, "spokes' likeness {likeness:?}");
    assert!(mapping.likeness_to_live(&hub) >= 0.5, "the hub is");
}
