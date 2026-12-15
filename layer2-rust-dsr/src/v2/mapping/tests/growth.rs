//! Growth: the grown mapping never exceeds its unit bound, every row stays
//! within its fan-out, merges and retirements keep the state consistent,
//! and the sparse mapping's size never changes with use.
use super::{grown, member, sparse, Events, DIMENSIONS};
use crate::v2::mapping::grown::{Grown, GrownConfig};
use crate::v2::mapping::{Event, Mapping, Stream};

fn small(max_units: usize, idle_events: u64) -> Grown {
    let config = GrownConfig {
        max_units,
        idle_events,
        ..GrownConfig::for_dimensions(DIMENSIONS)
    };
    Grown::new(config, 3).expect("a valid configuration")
}

#[test]
fn grown_never_exceeds_its_bound() {
    for (bound, idle) in [(8, 0), (8, u64::MAX), (32, 10)] {
        let mut mapping = small(bound, idle);
        for seed in 0..4 {
            Events::new(250, seed).teach(&mut mapping);
            let size = mapping.size();
            assert!(
                size.units <= bound,
                "{} units over the bound {bound}",
                size.units
            );
            let restored = Grown::restore(&mapping.save()).expect("state stays consistent");
            assert_eq!(restored.save(), mapping.save());
        }
        assert!(mapping.size().units > 0);
    }
}

#[test]
fn grown_connections_stay_within_fan_out() {
    let mut mapping = small(16, 5);
    Events::new(1000, 11).teach(&mut mapping);
    let config = GrownConfig::for_dimensions(DIMENSIONS);
    let pairs = (16 + 1) * 16;
    let bound = (pairs + 2 * 16) * config.fan_out;
    assert!(
        mapping.connections() <= bound,
        "{} entries",
        mapping.connections()
    );
}

/// Four balanced concepts (two at cosine 0.36, plus their opposites so the
/// centre stays near zero), then members where the near pair meets.
fn teach_meeting(mapping: &mut Grown) {
    let axis = |x: f32, y: f32, z: f32| {
        let mut v = vec![0.0f32; DIMENSIONS];
        (v[0], v[1], v[2]) = (x, y, z);
        v
    };
    let (a, b) = (axis(0.6, 0.8, 0.0), axis(0.6, 0.0, 0.8));
    let (c, d) = (axis(-0.6, -0.8, 0.0), axis(-0.6, 0.0, -0.8));
    let norm = 2.72f32.sqrt();
    let mid = axis(1.2 / norm, 0.8 / norm, 0.8 / norm);
    let mut stream = Stream::new(12, 12);
    for _ in 0..12 {
        for centre in [&a, &b, &c, &d] {
            let input = member(centre, &mut stream);
            mapping.learn(&Event {
                input: &input,
                context: &[],
                used: &[],
            });
        }
    }
    for _ in 0..8 {
        let meet = member(&mid, &mut stream);
        mapping.learn(&Event {
            input: &meet,
            context: &[],
            used: &[],
        });
    }
}

#[test]
fn grown_grows_with_coverage_and_merges_what_meets() {
    let mut mapping = grown();
    teach_meeting(&mut mapping);
    let units = mapping.size().units;
    assert!(units > 1 && units <= GrownConfig::for_dimensions(DIMENSIONS).max_units);
    let mut merging = Grown::new(
        GrownConfig {
            merge_above: 0.0,
            ..GrownConfig::for_dimensions(DIMENSIONS)
        },
        3,
    )
    .expect("a valid configuration");
    teach_meeting(&mut merging);
    assert!(
        merging.size().units < units,
        "a low merge threshold must merge"
    );
    assert!(Grown::restore(&merging.save()).is_ok());
}

#[test]
fn sparse_size_is_fixed_by_its_configuration() {
    let mut mapping = sparse();
    let before = mapping.size();
    Events::new(300, 13).teach(&mut mapping);
    assert_eq!(mapping.size(), before);
}
