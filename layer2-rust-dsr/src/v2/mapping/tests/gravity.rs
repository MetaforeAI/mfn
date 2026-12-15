//! Event gravity: off by default and then without effect; when on, a pair
//! never taught borrows from the pair its input unit is attracted to; the
//! affinity stays bounded per unit, survives merges and retirements, and
//! round-trips exactly. A version-2 state (before event gravity) is refused.
use super::state::{deterministic, round_trip};
use super::{bits, member, vector, Events, DIMENSIONS};
use crate::v2::mapping::grown::{Grown, GrownConfig};
use crate::v2::mapping::math::cosine;
use crate::v2::mapping::{Event, Mapping, MappingError, Stream};

fn config(event_gravity: f32, borrow: f32) -> GrownConfig {
    GrownConfig {
        event_gravity,
        borrow,
        ..GrownConfig::for_dimensions(DIMENSIONS)
    }
}

fn built(config: GrownConfig) -> Grown {
    Grown::new(config, 5).expect("a valid configuration")
}

#[test]
fn without_event_gravity_borrowing_changes_nothing() {
    let (mut plain, mut borrowing) = (built(config(0.0, 0.0)), built(config(0.0, 1.0)));
    Events::new(300, 41).teach(&mut plain);
    Events::new(300, 41).teach(&mut borrowing);
    assert_eq!(plain.connections(), borrowing.connections());
    let mut stream = Stream::new(41, 41);
    for _ in 0..20 {
        let (input, item) = (vector(&mut stream), vector(&mut stream));
        let read = |m: &Grown| bits(m.activate(&input, &[item.as_slice()]).values());
        assert_eq!(read(&plain), read(&borrowing));
    }
}

/// `times` events of fresh members of the concepts `input`, `context` and
/// `used`: a concept's unit rests on many inputs, as a published unit must.
fn teach(
    mapping: &mut Grown,
    [input, context, used]: [&[f32]; 3],
    times: usize,
    stream: &mut Stream,
) {
    for _ in 0..times {
        let [input, context, used] = [input, context, used].map(|c| member(c, stream));
        mapping.learn(&Event {
            input: &input,
            context: &[context.as_slice()],
            used: &[used.as_slice()],
        });
    }
}

/// `x` under context `c` leads to `t`; elsewhere `x` and `y` fire in one
/// event (under context `d`, `y` used). The pair (c, y) is never taught:
/// with borrowing, `y` under `c` is drawn toward `t` through its pull to
/// `x`; without, it is not. The taught pair still leads to `t`. Each is a
/// concept, taught through fresh members of it.
fn scenario(event_gravity: f32, borrow: f32) -> (f32, f32) {
    let mut mapping = built(config(event_gravity, borrow));
    Events::new(40, 42).teach(&mut mapping);
    let mut stream = Stream::new(42, 43);
    let [x, y, c, d, t] = [(); 5].map(|()| vector(&mut stream));
    // 24 events each: a concept's first members wait for its unit's birth
    // and teach nothing (20 taught before births waited for alike inputs).
    teach(&mut mapping, [&x, &c, &t], 24, &mut stream);
    teach(&mut mapping, [&x, &d, &y], 24, &mut stream);
    let toward = |input: &[f32]| cosine(&mapping.readout(input, &[c.as_slice()]).unwrap(), &t);
    (toward(&y), toward(&x))
}

#[test]
fn an_untaught_pair_borrows_from_the_attracted_one() {
    let (without, taught_without) = scenario(0.3, 0.0);
    let (with, taught_with) = scenario(0.3, 1.0);
    println!("REPORT unseen {without} -> {with}; taught {taught_without} -> {taught_with}");
    assert!(with > without + 0.2, "borrowing must draw y toward t");
    assert!(taught_with > 0.8 && taught_without > 0.8);
}

#[test]
fn affinity_stays_bounded_through_merges_and_retirements() {
    for (bound, idle, merge_above) in [(8, 0, 0.75), (16, 5, 0.0), (32, 10, 0.75)] {
        let config = GrownConfig {
            max_units: bound,
            idle_events: idle,
            merge_above,
            ..config(0.3, 1.0)
        };
        let mut mapping = built(config);
        for seed in 0..4 {
            Events::new(250, seed).teach(&mut mapping);
            let restored = Grown::restore(&mapping.save()).expect("state stays consistent");
            assert_eq!(restored.save(), mapping.save());
        }
        let pairs = (bound + 1) * bound;
        let tables = (pairs + 3 * bound) * config.fan_out;
        assert!(
            mapping.connections() <= tables,
            "{} entries",
            mapping.connections()
        );
    }
}

#[test]
fn event_gravity_round_trips_and_is_deterministic() {
    round_trip(built(config(0.3, 1.0)));
    deterministic(|| built(config(0.3, 1.0)));
}

#[test]
fn a_state_from_before_event_gravity_is_refused() {
    let mut saved = built(config(0.0, 0.0)).save();
    saved[8..10].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        Grown::restore(&saved).unwrap_err(),
        MappingError::UnsupportedVersion(2)
    );
}
