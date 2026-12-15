//! Codes and directions: a unit id names one unit for as long as it lives
//! and is never given to another (through merges, retirement, save/restore
//! and rows); a code is bounded, strongest first, named by live ids; a
//! unit's direction is unit length in the pool's space and points near the
//! input that founded it.
use super::{grown, member, sparse, vector, Events, DIMENSIONS};
use crate::v2::mapping::grown::{Grown, GrownConfig};
use crate::v2::mapping::rows::{apply, from_rows};
use crate::v2::mapping::{Codes, Event, Mapping, MappingError, RowState, Stream, CODE_WIDTH};
use std::collections::{BTreeMap, BTreeSet};

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let length = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (length(a) * length(b))
}

/// A small, busy population: frequent births, a low bound, quick
/// retirement and strong gravity, so units die by merge and by retirement.
fn churning() -> Grown {
    let config = GrownConfig {
        max_units: 6,
        rho_birth: 0.5,
        merge_above: 0.4,
        gravity: 1.0,
        pull_budget: 8.0,
        idle_events: 3,
        ..GrownConfig::for_dimensions(DIMENSIONS)
    };
    Grown::new(config, 3).expect("a valid configuration")
}

/// Live units as (slot, id, wins).
fn census(mapping: &Grown) -> Vec<(usize, u32, u64)> {
    let slots = mapping.unit_population().slots.iter().enumerate();
    let live = slots.filter_map(|(slot, unit)| unit.as_ref().map(|u| (slot, u.id, u.won)));
    live.collect()
}

#[test]
fn grown_unit_ids_are_never_reused_when_units_die_or_slots_are_reused() {
    let mut mapping = churning();
    let mut stream = Stream::new(21, 21);
    let (mut seen, mut dead) = (BTreeMap::<u32, u64>::new(), BTreeSet::new());
    let mut slot_ids = BTreeMap::<usize, BTreeSet<u32>>::new();
    for _ in 0..400 {
        let vectors: Vec<Vec<f32>> = (0..3).map(|_| vector(&mut stream)).collect();
        let used = [vectors[1].as_slice(), vectors[2].as_slice()];
        mapping.learn(&Event {
            input: &vectors[0],
            context: &[],
            used: &used,
        });
        let live = census(&mapping);
        let ids: BTreeSet<u32> = live.iter().map(|&(_, id, _)| id).collect();
        assert_eq!(ids.len(), live.len(), "no two live units share an id");
        for &(slot, id, won) in &live {
            assert!(!dead.contains(&id), "a dead unit's id is never given again");
            let before = seen.insert(id, won).unwrap_or(0);
            assert!(won >= before, "an id keeps naming the same unit");
            slot_ids.entry(slot).or_default().insert(id);
        }
        let gone = seen.keys().filter(|id| !ids.contains(id)).copied();
        dead.extend(gone.collect::<Vec<_>>());
    }
    assert!(!dead.is_empty(), "units died");
    assert!(
        slot_ids.values().any(|ids| ids.len() > 1),
        "a slot held more than one unit"
    );
    assert!(seen.len() > 6, "more units lived than the bound holds");
}

#[test]
fn grown_ids_survive_save_restore_rows_and_deltas() {
    let mut mapping = churning();
    Events::new(80, 4).teach(&mut mapping);
    let restored = Grown::restore(&mapping.save()).expect("restores");
    assert_eq!(census(&restored), census(&mapping));
    let rebuilt = from_rows(&mapping, &mapping.rows()).expect("rows rebuild");
    assert_eq!(census(&rebuilt), census(&mapping));
    let before = mapping.clone();
    Events::new(1, 5).teach(&mut mapping);
    let mut replayed = before.clone();
    apply(&mut replayed, &mapping.delta(&before)).expect("the delta applies");
    assert_eq!(census(&replayed), census(&mapping));
    let mut stream = Stream::new(6, 6);
    let probe = vector(&mut stream);
    assert_eq!(rebuilt.code(&probe), before.code(&probe));
    assert_eq!(replayed.code(&probe), mapping.code(&probe));
}

fn bounded_codes<M: Mapping + Codes>(mut mapping: M) {
    Events::new(150, 8).teach(&mut mapping);
    let mut centres = Stream::new(8, u64::from_le_bytes(*b"l2m-test"));
    let concepts: Vec<Vec<f32>> = (0..8).map(|_| vector(&mut centres)).collect();
    let mut stream = Stream::new(8, 8);
    let mut fired_any = false;
    for turn in 0..40 {
        let probe = member(&concepts[turn % concepts.len()], &mut stream);
        let code = mapping.code(&probe).expect("a valid input");
        assert!(code.len() <= CODE_WIDTH);
        fired_any |= !code.is_empty();
        let ids: BTreeSet<u32> = code.iter().map(|&(id, _)| id).collect();
        assert_eq!(ids.len(), code.len(), "distinct units");
        assert!(
            code.windows(2).all(|pair| pair[0].1 >= pair[1].1),
            "strongest first"
        );
        for (id, strength) in code {
            assert!(strength > 0.0 && strength <= 1.0, "strength {strength}");
            let direction = mapping.direction(id).expect("a fired unit lives");
            assert_eq!(direction.len(), DIMENSIONS);
            let length = direction.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((length - 1.0).abs() < 1e-5, "unit length, found {length}");
        }
    }
    assert!(fired_any, "a learned mapping fires units");
}

#[test]
fn grown_codes_are_bounded_strongest_first_and_named_by_live_units() {
    bounded_codes(grown());
}

#[test]
fn sparse_codes_are_bounded_strongest_first_and_named_by_live_units() {
    bounded_codes(sparse());
}

/// A pool's first embedding founds no unit (it is the centre then); the
/// second founds none either: it waits until enough alike inputs do, and
/// nothing fires and no unit has a direction. Once members of one concept have arrived, its published unit
/// fires for a member and points near the concept, never at one member.
#[test]
fn a_unit_founded_by_one_input_is_not_read_until_enough_inputs_arrived() {
    let mut stream = Stream::new(10, 10);
    let (input, other) = (vector(&mut stream), vector(&mut stream));
    let mut mapping = grown();
    for (founder, live) in [(&input, 0), (&other, 0)] {
        mapping.learn(&Event {
            input: founder,
            context: &[],
            used: &[],
        });
        assert_eq!(mapping.unit_population().live(), live);
        assert_eq!(mapping.code(founder), Ok(Vec::new()), "nothing published");
    }
    assert_eq!(mapping.direction(0), None);
    let [concept, foil_a, foil_b] = [(); 3].map(|()| vector(&mut stream));
    let members: Vec<Vec<f32>> = (0..12).map(|_| member(&concept, &mut stream)).collect();
    for member_c in &members {
        let [a, b] = [&foil_a, &foil_b].map(|c| member(c, &mut stream));
        mapping.learn(&Event {
            input: member_c,
            context: &[],
            used: &[a.as_slice(), b.as_slice()],
        });
    }
    let code = mapping.code(&member(&concept, &mut stream)).expect("valid");
    let direction = mapping.direction(code[0].0).expect("the concept's unit");
    assert!(
        cosine(&direction, &concept) > 0.9,
        "points near the concept"
    );
    let nearest = members.iter().map(|m| cosine(&direction, m));
    assert!(nearest.fold(0.0f32, f32::max) < 0.999, "at no one member");
}

#[test]
fn a_sparse_column_learned_toward_a_concept_points_near_it() {
    let mut mapping = sparse();
    let mut stream = Stream::new(11, 11);
    let concept = vector(&mut stream);
    for _ in 0..300 {
        let (input, other) = (member(&concept, &mut stream), vector(&mut stream));
        mapping.learn(&Event {
            input: &input,
            context: &[],
            used: &[other.as_slice()],
        });
    }
    let code = mapping.code(&concept).expect("a valid input");
    let direction = mapping.direction(code[0].0).expect("a column lives");
    let near = cosine(&direction, &concept);
    assert!(
        near > 0.9,
        "the strongest column points near the concept: {near}"
    );
}

#[test]
fn unknown_units_have_no_direction_and_a_fresh_grown_mapping_fires_nothing() {
    let fresh = grown();
    let mut stream = Stream::new(12, 12);
    assert_eq!(fresh.code(&vector(&mut stream)), Ok(Vec::new()));
    assert_eq!(fresh.direction(0), None);
    let mut learned = grown();
    Events::new(20, 12).teach(&mut learned);
    assert_eq!(learned.direction(u32::MAX), None);
    let columns = sparse();
    assert!(columns.direction(47).is_some());
    assert_eq!(columns.direction(48), None, "past the last column");
    assert_eq!(columns.direction(u32::MAX), None);
}

fn refuses_bad_inputs<M: Mapping + Codes>(mapping: M) {
    let short = vec![0.5f32; DIMENSIONS - 1];
    let long = vec![0.5f32; DIMENSIONS + 1];
    let expected = |found| MappingError::DimensionMismatch {
        expected: DIMENSIONS,
        found,
    };
    assert_eq!(mapping.code(&short), Err(expected(DIMENSIONS - 1)));
    assert_eq!(mapping.code(&long), Err(expected(DIMENSIONS + 1)));
    assert_eq!(mapping.code(&[]), Err(expected(0)));
    assert_eq!(
        mapping.code(&vec![0.0; DIMENSIONS]),
        Err(MappingError::ZeroLength)
    );
    let mut poisoned = vec![0.5f32; DIMENSIONS];
    poisoned[3] = f32::NAN;
    assert_eq!(mapping.code(&poisoned), Err(MappingError::NonFinite));
}

#[test]
fn codes_refuse_wrong_length_zero_and_non_finite_inputs() {
    let mut learned = grown();
    Events::new(20, 13).teach(&mut learned);
    refuses_bad_inputs(learned);
    refuses_bad_inputs(sparse());
}
