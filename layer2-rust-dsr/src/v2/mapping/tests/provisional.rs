//! What a mapping publishes (its rows, its saved state and every read)
//! never rests on fewer than `PUBLISH_AFTER` distinct inputs: after 1 to
//! `PUBLISH_AFTER - 1` single-embedding learns no input, nor its centred
//! form, is in any of them; a grown mapping founds no unit at the zero
//! vector; a published vector moves only with enough distinct inputs (the
//! same input repeated moves it not at all); once published, rows and saved
//! state restore exactly, and a restart drops what was still provisional.
use super::{grown, member, sparse, vector};
use crate::v2::mapping::grown::Grown;
use crate::v2::mapping::provisional::PUBLISH_AFTER;
use crate::v2::mapping::rows::{from_rows, Row, RowState};
use crate::v2::mapping::{Codes, Event, Mapping, Stream};
use crate::v2::tests::traces::{binary_copy, forms, text_copy};

fn alone<M: Mapping>(mapping: &mut M, input: &[f32]) {
    mapping.learn(&Event {
        input,
        context: &[],
        used: &[],
    });
}

/// Every byte a mapping would write or answer for `probes`: its rows, its
/// saved state, and each probe's readout and relation as f32 bytes.
fn everything<M: Mapping + RowState>(mapping: &M, probes: &[Vec<f32>]) -> Vec<u8> {
    let rows = mapping.rows();
    let mut bytes: Vec<u8> = rows
        .iter()
        .flat_map(|(k, v)| [k.as_slice(), v].concat())
        .collect();
    bytes.extend(mapping.save());
    for probe in probes {
        let readout = mapping.readout(probe, &[]).expect("a valid probe");
        bytes.extend(readout.iter().flat_map(|v| v.to_le_bytes()));
        let related = mapping.relation(probe, &[]).expect("a valid probe");
        bytes.extend(related.into_iter().flatten().flat_map(f32::to_le_bytes));
    }
    bytes
}

fn keeps_no_trace<M: Mapping + RowState + Codes>(make: impl Fn() -> M, name: &str) {
    let mut stream = Stream::new(31, 31);
    let inputs: Vec<Vec<f32>> = (1..PUBLISH_AFTER).map(|_| vector(&mut stream)).collect();
    for count in 1..PUBLISH_AFTER {
        let mut mapping = make();
        inputs[..count].iter().for_each(|x| alone(&mut mapping, x));
        let bytes = everything(&mapping, &inputs[..count]);
        let targets = forms(&inputs[..count]);
        let found = binary_copy(&bytes, &targets);
        assert_eq!(found, None, "{name}: an input's form after {count} learns");
        assert!(!text_copy(&bytes, &targets), "{name}: as text");
        let directions = (0..64).filter_map(|unit| mapping.direction(unit));
        for direction in directions {
            let stored = direction
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>();
            assert_eq!(binary_copy(&stored, &targets), None, "{name}: a direction");
        }
    }
}

#[test]
fn fewer_than_enough_inputs_leave_no_trace_in_rows_state_or_reads() {
    keeps_no_trace(grown, "grown");
    keeps_no_trace(sparse, "sparse");
}

/// Before enough inputs no unit exists at all, live or published: unrelated
/// inputs wait for a birth (the live state used to found a provisional unit
/// at the first one, which the rows left out).
#[test]
fn grown_publishes_no_unit_and_no_centre_before_enough_inputs() {
    let mut mapping = grown();
    let mut stream = Stream::new(32, 32);
    let mut inputs = Vec::new();
    for count in 1..PUBLISH_AFTER {
        inputs.push(vector(&mut stream));
        alone(&mut mapping, &inputs[count - 1]);
        let rows = mapping.rows();
        assert_eq!(rows.len(), 1, "the header alone after {count} learns");
        assert!(mapping.code(&vector(&mut stream)).unwrap().is_empty());
        assert_eq!(mapping.size().units, 0);
        let live = mapping.unit_population().slots.iter().flatten();
        let centres: Vec<u8> = live
            .flat_map(|unit| unit.centre.clone())
            .flat_map(f32::to_le_bytes)
            .collect();
        assert!(
            centres.is_empty(),
            "no unit, live or published, after {count} learns"
        );
        assert_eq!(binary_copy(&centres, &forms(&inputs)), None);
    }
}

#[test]
fn sparse_publishes_no_moved_column_before_enough_inputs() {
    let fresh = sparse().rows();
    let mut mapping = sparse();
    let mut stream = Stream::new(33, 33);
    for count in 1..PUBLISH_AFTER {
        alone(&mut mapping, &vector(&mut stream));
        let columns = |rows: &[Row]| -> Vec<Row> {
            rows.iter()
                .filter(|(key, _)| key[0] == 1)
                .cloned()
                .collect()
        };
        assert_eq!(columns(&mapping.rows()), columns(&fresh), "after {count}");
    }
}

#[test]
fn grown_founds_no_unit_at_the_zero_vector() {
    let mut mapping = grown();
    let mut stream = Stream::new(34, 34);
    alone(&mut mapping, &vector(&mut stream));
    assert_eq!(
        mapping.unit_population().live(),
        0,
        "one input has no direction"
    );
    let concepts: Vec<Vec<f32>> = (0..6).map(|_| vector(&mut stream)).collect();
    for turn in 0..200 {
        let [input, used] = [turn, turn + 1].map(|k| member(&concepts[k % 6], &mut stream));
        mapping.learn(&Event {
            input: &input,
            context: &[],
            used: &[used.as_slice()],
        });
        for unit in mapping.unit_population().slots.iter().flatten() {
            let length = unit.centre.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!(
                (length - 1.0).abs() < 1e-4,
                "a unit centre of length {length}"
            );
        }
    }
    assert!(mapping.unit_population().live() > 0, "units were checked");
}

/// `count` members of `concepts` far-apart concepts, round robin: a
/// member is its concept's centre plus a little seeded noise.
fn members(concepts: usize, count: usize, seed: u64) -> Vec<Vec<f32>> {
    let mut stream = Stream::new(seed, seed);
    let centres: Vec<Vec<f32>> = (0..concepts).map(|_| vector(&mut stream)).collect();
    let each = |index: usize| member(&centres[index % concepts], &mut stream);
    (0..count).map(each).collect()
}

fn teach_pairs<M: Mapping>(mapping: &mut M, inputs: &[Vec<f32>]) {
    for pair in inputs.windows(2) {
        mapping.learn(&Event {
            input: &pair[1],
            context: &[],
            used: &[pair[0].as_slice()],
        });
    }
}

fn restores_exactly<M: Mapping + RowState>(mapping: &M, template: &M) -> M {
    let rows = mapping.rows();
    let rebuilt = from_rows(template, &rows).expect("published rows restore");
    assert_eq!(rebuilt.save(), mapping.save(), "rows give the saved state");
    let restored = M::restore(&mapping.save()).expect("a saved state restores");
    assert_eq!(restored.rows(), rows, "save -> restore keeps every row");
    restored
}

#[test]
fn grown_publishes_once_enough_inputs_arrived_and_restores_exactly() {
    let mut mapping = grown();
    teach_pairs(&mut mapping, &members(3, 60, 35));
    let published = mapping.size().units;
    assert!(
        published >= 3,
        "every concept's unit published: {published}"
    );
    let restored = restores_exactly(&mapping, &grown());
    let ids = |m: &Grown| -> Vec<u32> {
        let slots = m.unit_population().slots.iter().flatten();
        slots.map(|unit| unit.id).collect()
    };
    assert_eq!(restored.size().units, published);
    assert!(ids(&restored).iter().all(|id| ids(&mapping).contains(id)));
    for input in members(3, 6, 36) {
        let code = mapping.code(&input).unwrap();
        assert!(!code.is_empty(), "a member fires a published unit");
        assert!(code
            .iter()
            .all(|&(unit, _)| mapping.direction(unit).is_some()));
        assert_eq!(
            code,
            restored.code(&input).unwrap(),
            "the same after restart"
        );
    }
}

#[test]
fn sparse_publishes_once_enough_inputs_arrived_and_restores_exactly() {
    let fresh = sparse().rows();
    let mut mapping = sparse();
    teach_pairs(&mut mapping, &members(3, 60, 37));
    let rows = mapping.rows();
    let moved = rows.iter().zip(&fresh).filter(|(a, b)| a != b);
    assert!(moved.filter(|(row, _)| row.0[0] == 1).count() > 0);
    restores_exactly(&mapping, &sparse());
}

/// Every published unit's direction (ids below 512).
fn directions<M: Codes>(mapping: &M) -> Vec<Option<Vec<f32>>> {
    (0..512).map(|unit| mapping.direction(unit)).collect()
}

/// After a restart (nothing provisional left), one input learned again and
/// again moves no published vector (unit or column, and the centre that
/// renders them); enough distinct inputs do.
fn repetition_moves_nothing<M: Mapping + RowState + Codes>(mut mapping: M, name: &str) {
    teach_pairs(&mut mapping, &members(2, 80, 38));
    let mut restarted = M::restore(&mapping.save()).expect("a saved state restores");
    let before = directions(&restarted);
    assert!(
        before.iter().any(Option::is_some),
        "{name}: something published"
    );
    let repeated = members(2, 1, 40).remove(0);
    for _ in 0..12 {
        alone(&mut restarted, &repeated);
    }
    assert_eq!(directions(&restarted), before, "{name}: one input repeated");
    for input in members(2, 2 * PUBLISH_AFTER, 43) {
        alone(&mut restarted, &input);
    }
    assert_ne!(
        directions(&restarted),
        before,
        "{name}: enough distinct inputs"
    );
}

#[test]
fn one_input_repeated_never_moves_a_published_vector() {
    repetition_moves_nothing(grown(), "grown");
    repetition_moves_nothing(sparse(), "sparse");
}

/// A mapping holding provisional state reads exactly as its restart does.
fn reads_only_what_is_published<M: Mapping + Codes>(mut mapping: M, name: &str) {
    teach_pairs(&mut mapping, &members(2, 9, 41));
    let restored = M::restore(&mapping.save()).expect("a saved state restores");
    for input in members(3, 6, 42) {
        let read = |m: &M| {
            (
                m.readout(&input, &[]),
                m.relation(&input, &[]),
                m.code(&input),
            )
        };
        assert_eq!(read(&mapping), read(&restored), "{name}");
    }
    assert_eq!(directions(&mapping), directions(&restored), "{name}");
}

#[test]
fn reads_see_the_published_state_only() {
    reads_only_what_is_published(grown(), "grown");
    reads_only_what_is_published(sparse(), "sparse");
}
