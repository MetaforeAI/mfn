//! The mappings work on directions: every embedding is taken at unit length
//! at the mapping's boundary, so a state, an activation and a readout depend
//! only on each embedding's direction; a zero-length embedding is refused;
//! and no finite embedding, however large or small, leaves a state that
//! cannot be restored.
use super::{bits, grown, member, sparse, vector, Events};
use crate::v2::mapping::grown::{Grown, GrownConfig};
use crate::v2::mapping::rows::from_rows;
use crate::v2::mapping::sparse::{Sparse, SparseConfig};
use crate::v2::mapping::{Delta, Event, Mapping, MappingError, RowState, Stream};

/// `values` at unit length, computed in f64.
fn unit(values: &[f32]) -> Vec<f32> {
    let squared: f64 = values.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
    let length = squared.sqrt();
    values
        .iter()
        .map(|&v| (f64::from(v) / length) as f32)
        .collect()
}

fn scaled(values: &[f32], scale: f32) -> Vec<f32> {
    values.iter().map(|&v| v * scale).collect()
}

const SCALES: [f32; 6] = [3.0, 1e30, 1e-30, 0.5, 2.0e-3, 3.0e38];

fn learn<M: Mapping>(mapping: &mut M, vectors: &[Vec<f32>]) {
    let context = [vectors[1].as_slice(), vectors[2].as_slice()];
    let used = [vectors[3].as_slice()];
    mapping.learn(&Event {
        input: &vectors[0],
        context: &context,
        used: &used,
    });
}

fn same_as_directions<M: Mapping>(make: impl Fn() -> M) {
    let mut stream = Stream::new(31, 31);
    let (mut raw, mut directed) = (make(), make());
    for step in 0..60 {
        let vectors: Vec<Vec<f32>> = (0..4)
            .map(|item| scaled(&vector(&mut stream), SCALES[(step + item) % SCALES.len()]))
            .collect();
        let units: Vec<Vec<f32>> = vectors.iter().map(|v| unit(v)).collect();
        learn(&mut raw, &vectors);
        learn(&mut directed, &units);
    }
    assert_eq!(raw.save(), directed.save(), "the state learns directions");
    let input = scaled(&vector(&mut stream), 1e30);
    let item = scaled(&vector(&mut stream), 1e-30);
    let (unit_input, unit_item) = (unit(&input), unit(&item));
    let read = raw.activate(&input, &[&item]);
    let read_unit = directed.activate(&unit_input, &[&unit_item]);
    assert_eq!(bits(read.values()), bits(read_unit.values()));
    let out = raw.readout(&input, &[&item]).unwrap();
    let out_unit = directed.readout(&unit_input, &[&unit_item]).unwrap();
    assert_eq!(bits(&out), bits(&out_unit));
}

#[test]
fn grown_learns_and_reads_only_directions() {
    same_as_directions(grown);
}

#[test]
fn sparse_learns_and_reads_only_directions() {
    same_as_directions(sparse);
}

/// The review's reproduction: at 16 dimensions, all-3e38 and all-(-3e38) as
/// input and used, then swapped. The state must save, restore and rebuild
/// from its rows.
fn extremes_stay_restorable<M: RowState>(mut mapping: M) {
    let (high, low) = (vec![3e38f32; 16], vec![-3e38f32; 16]);
    for (input, used) in [(&high, &low), (&low, &high)] {
        mapping.learn(&Event {
            input,
            context: &[],
            used: &[used.as_slice()],
        });
    }
    assert_eq!(mapping.learned_events(), 2, "both learns are taken");
    let saved = mapping.save();
    let restored = M::restore(&saved).expect("the state restores");
    assert_eq!(restored.save(), saved);
    from_rows(&mapping, &mapping.rows()).expect("the rows rebuild");
    let readout = mapping.readout(&high, &[]).unwrap();
    assert!(readout.iter().all(|value| value.is_finite()));
}

#[test]
fn grown_extremes_stay_restorable() {
    extremes_stay_restorable(Grown::new(GrownConfig::for_dimensions(16), 3).unwrap());
}

#[test]
fn sparse_extremes_stay_restorable() {
    let config = SparseConfig {
        units: 32,
        ..SparseConfig::for_dimensions(16)
    };
    extremes_stay_restorable(Sparse::new(config, 3).unwrap());
}

fn length(values: &[f32]) -> f32 {
    values.iter().map(|v| v * v).sum::<f32>().sqrt()
}

/// One 1e30-scaled embedding must not leave the centre so far out that the
/// readout is all zero for every later read.
fn one_huge_embedding_is_forgotten<M: Mapping>(mut mapping: M) {
    let mut stream = Stream::new(5, 5);
    let huge: Vec<Vec<f32>> = (0..4)
        .map(|item| scaled(&vector(&mut stream), if item == 0 { 1e30 } else { 1.0 }))
        .collect();
    learn(&mut mapping, &huge);
    Events::new(100, 6).teach(&mut mapping);
    let mut centres = Stream::new(6, u64::from_le_bytes(*b"l2m-test"));
    let probe = member(&vector(&mut centres), &mut stream);
    let readout = mapping.readout(&probe, &[]).unwrap();
    assert!(
        (length(&readout) - 1.0).abs() < 1e-3,
        "unit length, got {}",
        length(&readout)
    );
}

#[test]
fn grown_forgets_one_huge_embedding() {
    one_huge_embedding_is_forgotten(grown());
}

#[test]
fn sparse_forgets_one_huge_embedding() {
    one_huge_embedding_is_forgotten(sparse());
}

fn zero_is_refused<M: RowState>(mut mapping: M) {
    Events::new(10, 8).teach(&mut mapping);
    let mut stream = Stream::new(8, 8);
    let (input, zero) = (vector(&mut stream), vec![0.0f32; super::DIMENSIONS]);
    let before = mapping.clone();
    mapping.learn(&Event {
        input: &input,
        context: &[&zero],
        used: &[],
    });
    assert_eq!(mapping.learned_events(), before.learned_events());
    let delta = mapping.delta(&before);
    assert_eq!(delta.put.len(), 1, "only the header (its refused count)");
    let refusal = mapping.activate(&zero, &[]);
    assert_eq!(refusal.refusal(), Some(&MappingError::ZeroLength));
    assert_eq!(
        mapping.readout(&input, &[&zero]),
        Err(MappingError::ZeroLength)
    );
}

#[test]
fn grown_refuses_a_zero_length_embedding() {
    zero_is_refused(grown());
}

#[test]
fn sparse_refuses_a_zero_length_embedding() {
    zero_is_refused(sparse());
}

fn corrupt<T: std::fmt::Debug>(found: Result<T, MappingError>) {
    assert!(matches!(found, Err(MappingError::Corrupt(_))), "{found:?}");
}

#[test]
fn a_grown_delta_that_would_not_restore_is_refused() {
    let mut mapping = grown();
    Events::new(40, 9).teach(&mut mapping);
    let first = Delta {
        put: mapping.rows(),
        delete: Vec::new(),
    };
    mapping
        .check_delta(None, &first)
        .expect("a sound state passes");
    let mut poisoned = mapping.clone();
    poisoned.poison_centre();
    corrupt(poisoned.check_delta(Some(&mapping), &poisoned.delta(&mapping)));
    let whole = Delta {
        put: poisoned.rows(),
        delete: Vec::new(),
    };
    corrupt(poisoned.check_delta(None, &whole));
    let mut dangling = mapping.clone();
    dangling.drop_named_unit().expect("a learned connection");
    corrupt(dangling.check_delta(Some(&mapping), &dangling.delta(&mapping)));
}

#[test]
fn a_sparse_delta_with_a_non_finite_row_is_refused() {
    let before = sparse();
    let mut mapping = before.clone();
    Events::new(5, 10).teach(&mut mapping);
    let mut delta = mapping.delta(&before);
    mapping.check_delta(Some(&before), &delta).expect("sound");
    let nan = f32::NAN.to_bits().to_le_bytes();
    delta.put[1].1[8..12].copy_from_slice(&nan);
    corrupt(mapping.check_delta(Some(&before), &delta));
}
