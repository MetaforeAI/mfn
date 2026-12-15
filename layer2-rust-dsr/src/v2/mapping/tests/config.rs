//! A configuration no state could be saved and restored with is refused at
//! construction; every configuration that constructs gives a state that
//! restores, with the edge values the bench uses.
use super::DIMENSIONS;
use crate::v2::mapping::grown::{Grown, GrownConfig};
use crate::v2::mapping::sparse::{Sparse, SparseConfig};
use crate::v2::mapping::{Mapping, MappingError};

const NON_FINITE: [f32; 3] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];

type GrownField = fn(&mut GrownConfig) -> &mut f32;
type SparseField = fn(&mut SparseConfig) -> &mut f32;

const GROWN_FLOATS: [GrownField; 11] = [
    |c| &mut c.rho_birth,
    |c| &mut c.gather,
    |c| &mut c.merge_above,
    |c| &mut c.learning_rate,
    |c| &mut c.gravity,
    |c| &mut c.pull_budget,
    |c| &mut c.persistence,
    |c| &mut c.input_share,
    |c| &mut c.spread,
    |c| &mut c.event_gravity,
    |c| &mut c.borrow,
];

const SPARSE_FLOATS: [SparseField; 5] = [
    |c| &mut c.learning_rate,
    |c| &mut c.feed_rate,
    |c| &mut c.persistence,
    |c| &mut c.input_share,
    |c| &mut c.match_floor,
];

fn refused<M: std::fmt::Debug>(built: Result<M, MappingError>) -> bool {
    matches!(built, Err(MappingError::InvalidConfig(_)))
}

#[test]
fn grown_refuses_a_non_finite_parameter_at_construction() {
    for field in GROWN_FLOATS {
        for bad in NON_FINITE {
            let mut config = GrownConfig::for_dimensions(DIMENSIONS);
            *field(&mut config) = bad;
            assert!(refused(Grown::new(config, 1)), "{config:?}");
        }
    }
    let zero = GrownConfig {
        code_width: 0,
        ..GrownConfig::for_dimensions(DIMENSIONS)
    };
    assert!(refused(Grown::new(zero, 1)));
}

#[test]
fn sparse_refuses_a_non_finite_parameter_at_construction() {
    for field in SPARSE_FLOATS {
        for bad in NON_FINITE {
            let mut config = SparseConfig::for_dimensions(DIMENSIONS);
            *field(&mut config) = bad;
            assert!(refused(Sparse::new(config, 1)), "{config:?}");
        }
    }
    let zero = SparseConfig {
        units: 0,
        ..SparseConfig::for_dimensions(DIMENSIONS)
    };
    assert!(refused(Sparse::new(zero, 1)));
}

fn restores<M: Mapping>(mapping: &M) -> bool {
    M::restore(&mapping.save()).is_ok_and(|restored| restored.save() == mapping.save())
}

#[test]
fn every_constructed_state_restores() {
    let edge = GrownConfig {
        pull_budget: f32::MAX,
        gravity: 0.0,
        spread: 0.0,
        ..GrownConfig::for_dimensions(DIMENSIONS)
    };
    for config in [GrownConfig::for_dimensions(DIMENSIONS), edge] {
        let mut grown = Grown::new(config, 2).expect("a valid configuration");
        assert!(restores(&grown));
        super::Events::new(30, 2).teach(&mut grown);
        assert!(restores(&grown));
    }
    let sparse = Sparse::new(SparseConfig::for_dimensions(DIMENSIONS), 2).unwrap();
    assert!(restores(&sparse));
}
