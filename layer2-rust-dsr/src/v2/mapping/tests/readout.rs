//! The readout: one unit-length pattern in the embedding space per call,
//! read only, refused on bad input, restored exactly, and carrying the
//! learned conjunction to a plain cosine against raw embeddings.
use super::{bits, grown, member, sparse, vector, Events, DIMENSIONS};
use crate::v2::mapping::{Event, Mapping, MappingError, Stream};

fn length(values: &[f32]) -> f32 {
    values.iter().map(|v| v * v).sum::<f32>().sqrt()
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    dot / (length(a) * length(b))
}

fn unit_and_read_only<M: Mapping>(mut mapping: M) {
    Events::new(100, 21).teach(&mut mapping);
    let before = mapping.save();
    let mut centres = Stream::new(21, u64::from_le_bytes(*b"l2m-test"));
    let concepts: Vec<Vec<f32>> = (0..8).map(|_| vector(&mut centres)).collect();
    let mut stream = Stream::new(21, 21);
    for turn in 0..20 {
        let input = member(&concepts[turn % concepts.len()], &mut stream);
        let item = member(&concepts[(turn + 1) % concepts.len()], &mut stream);
        for context in [vec![item.as_slice()], vec![]] {
            let pattern = mapping.readout(&input, &context).expect("a checked call");
            assert_eq!(pattern.len(), DIMENSIONS);
            assert!((length(&pattern) - 1.0).abs() < 1e-5, "unit length");
        }
    }
    assert_eq!(mapping.save(), before, "readout must not change the state");
}

#[test]
fn grown_readout_is_unit_length_and_read_only() {
    unit_and_read_only(grown());
}

#[test]
fn sparse_readout_is_unit_length_and_read_only() {
    unit_and_read_only(sparse());
}

#[test]
fn a_never_taught_grown_readout_points_nowhere() {
    let pattern = grown().readout(&[0.5; DIMENSIONS], &[]).expect("checked");
    assert_eq!(pattern, vec![0.0; DIMENSIONS]);
}

fn refuses_bad_calls<M: Mapping>(mapping: &M) {
    let short = [0.1f32; DIMENSIONS - 1];
    assert!(matches!(
        mapping.readout(&short, &[]),
        Err(MappingError::DimensionMismatch { .. })
    ));
    let mut bad = vec![0.1f32; DIMENSIONS];
    bad[5] = f32::INFINITY;
    let good = vec![0.1f32; DIMENSIONS];
    assert_eq!(
        mapping.readout(&good, &[bad.as_slice()]),
        Err(MappingError::NonFinite)
    );
}

#[test]
fn readouts_refuse_bad_calls() {
    refuses_bad_calls(&grown());
    refuses_bad_calls(&sparse());
}

fn restores_exactly<M: Mapping>(mut mapping: M) {
    Events::new(150, 22).teach(&mut mapping);
    let restored = M::restore(&mapping.save()).expect("restores");
    let mut stream = Stream::new(22, 22);
    let (input, item) = (vector(&mut stream), vector(&mut stream));
    let read = |m: &M| m.readout(&input, &[item.as_slice()]).expect("checked");
    assert_eq!(bits(&read(&mapping)), bits(&read(&restored)));
}

#[test]
fn readouts_restore_exactly() {
    restores_exactly(grown());
    restores_exactly(sparse());
}

/// One input under two contexts leads to two different used patterns; the
/// readout under each context is closer, by plain cosine against the raw
/// used embeddings, to its own used pattern.
fn carries_the_conjunction<M: Mapping>(mut mapping: M) {
    let mut stream = Stream::new(23, 23);
    let [input, first, second, used_first, used_second] = [(); 5].map(|()| vector(&mut stream));
    let mut members = Stream::new(12, 12);
    for _ in 0..30 {
        for (context, used) in [(&first, &used_first), (&second, &used_second)] {
            let [input, context, used] = [&input, context, used].map(|c| member(c, &mut members));
            mapping.learn(&Event {
                input: &input,
                context: &[context.as_slice()],
                used: &[used.as_slice()],
            });
        }
    }
    let under = |context: &[f32]| mapping.readout(&input, &[context]).expect("checked");
    let (a, b) = (under(&first), under(&second));
    assert!(cosine(&a, &used_first) > cosine(&a, &used_second));
    assert!(cosine(&b, &used_second) > cosine(&b, &used_first));
}

#[test]
fn grown_readout_carries_the_conjunction() {
    carries_the_conjunction(grown());
}

#[test]
fn sparse_readout_carries_the_conjunction() {
    carries_the_conjunction(sparse());
}
