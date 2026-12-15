//! Reading never writes; a never-taught mapping is the fresh one; bad calls
//! are refused, not guessed at; learning a conjunction changes activations.
use super::{bits, grown, member, sparse, vector, Events, DIMENSIONS};
use crate::v2::mapping::{Event, Mapping, MappingError, Stream};

fn read_only<M: Mapping>(mut mapping: M) {
    Events::new(100, 5).teach(&mut mapping);
    let before = mapping.save();
    let mut stream = Stream::new(5, 5);
    for _ in 0..20 {
        let (input, item) = (vector(&mut stream), vector(&mut stream));
        mapping.activate(&input, &[item.as_slice()]);
        mapping.activate(&input, &[]);
    }
    assert_eq!(mapping.save(), before, "activate must not change the state");
}

#[test]
fn grown_activate_is_read_only() {
    read_only(grown());
}

#[test]
fn sparse_activate_is_read_only() {
    read_only(sparse());
}

fn untaught_is_fresh<M: Mapping>(make: impl Fn() -> M) {
    let (control, fresh) = (make(), make());
    assert_eq!(control.save(), fresh.save());
    let mut stream = Stream::new(6, 6);
    let (input, item) = (vector(&mut stream), vector(&mut stream));
    let a = control.activate(&input, &[item.as_slice()]);
    let b = fresh.activate(&input, &[item.as_slice()]);
    assert_eq!(bits(a.values()), bits(b.values()));
}

#[test]
fn a_never_taught_grown_mapping_is_the_fresh_one() {
    untaught_is_fresh(grown);
    assert!(grown()
        .activate(&[0.5; DIMENSIONS], &[])
        .values()
        .is_empty());
}

#[test]
fn a_never_taught_sparse_mapping_is_the_fresh_one() {
    untaught_is_fresh(sparse);
}

fn refuses_bad_calls<M: Mapping>(mut mapping: M) {
    let short = [0.1f32; DIMENSIONS - 1];
    let refused = mapping.activate(&short, &[]);
    assert!(matches!(
        refused.refusal(),
        Some(MappingError::DimensionMismatch { .. })
    ));
    let mut bad = vec![0.1f32; DIMENSIONS];
    bad[3] = f32::NAN;
    let good = vec![0.1f32; DIMENSIONS];
    let refused = mapping.activate(&good, &[bad.as_slice()]);
    assert_eq!(refused.refusal(), Some(&MappingError::NonFinite));
    let before = mapping.save();
    mapping.learn(&Event {
        input: &good,
        context: &[],
        used: &[bad.as_slice()],
    });
    assert_ne!(mapping.save(), before, "the refusal is counted");
    let after = M::restore(&mapping.save()).unwrap();
    assert_eq!(
        after.activate(&good, &[]),
        M::restore(&before).unwrap().activate(&good, &[])
    );
}

#[test]
fn grown_refuses_bad_calls() {
    let mut mapping = grown();
    Events::new(20, 8).teach(&mut mapping);
    refuses_bad_calls(mapping);
}

#[test]
fn sparse_refuses_bad_calls() {
    refuses_bad_calls(sparse());
}

/// Two contexts, one input, two different used patterns (each a concept
/// whose members arrive): after learning, the input's activation under each
/// context is closer to its own used pattern.
fn learns_a_conjunction<M: Mapping>(mut mapping: M) {
    let mut stream = Stream::new(10, 10);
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
    let under = |context: &[f32]| mapping.activate(&input, &[context]);
    let (target_first, target_second) = (
        mapping.activate(&used_first, &[]),
        mapping.activate(&used_second, &[]),
    );
    let (a, b) = (under(&first), under(&second));
    println!(
        "REPORT a: {} {} b: {} {}",
        a.similarity(&target_first),
        a.similarity(&target_second),
        b.similarity(&target_first),
        b.similarity(&target_second)
    );
    assert!(a.similarity(&target_first) > a.similarity(&target_second));
    assert!(b.similarity(&target_second) > b.similarity(&target_first));
}

#[test]
fn grown_learns_a_conjunction() {
    learns_a_conjunction(grown());
}

#[test]
fn sparse_learns_a_conjunction() {
    learns_a_conjunction(sparse());
}
