//! What a grown event teaches: everything used with the input, wherever it
//! lies, except the input itself again (a copy of the input teaches nothing;
//! an event with nothing else teaches no connection, so nothing decays), in
//! both directions; and what a read
//! predicts is specific: a unit that many inputs lead to counts for less
//! (read through the readout: the relation readout leaves out every unit
//! of the input's code, which in a world of a few units holds most of them).
//! An embedding no unit covers is no concept yet: as context item it teaches
//! nothing and decays nothing, and as input or used item it teaches only
//! through the units near it (none near: nothing taught, nothing decays).
//! `sparse` too relates an input to a used item on its own side of the
//! centre.
use super::{grown, member, sparse, vector, DIMENSIONS};
use crate::v2::mapping::grown::{Grown, RHO_NEAR};
use crate::v2::mapping::rows::{Row, RowState};
use crate::v2::mapping::{Event, Mapping, Stream};

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let length = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (length(a) * length(b))
}

/// Far-apart concept centres (orthogonal: one unit each) and a stream for
/// their members.
fn concepts(count: usize, seed: u64) -> (Vec<Vec<f32>>, Stream) {
    let axis = |index: usize| {
        (0..DIMENSIONS)
            .map(|d| f32::from(u8::from(d == index)))
            .collect()
    };
    ((0..count).map(axis).collect(), Stream::new(seed, seed))
}

/// `input`'s concept arrived with each of `with`'s, `turns` times.
fn arrive(
    mapping: &mut Grown,
    centres: &[Vec<f32>],
    input: usize,
    with: &[usize],
    stream: &mut Stream,
    turns: usize,
) {
    for _ in 0..turns {
        let arriving = member(&centres[input], stream);
        let window: Vec<Vec<f32>> = with.iter().map(|&c| member(&centres[c], stream)).collect();
        let used: Vec<&[f32]> = window.iter().map(Vec::as_slice).collect();
        mapping.learn(&Event {
            input: &arriving,
            context: &[],
            used: &used,
        });
    }
}

/// The published feed-forward rows (kind 2).
fn connections(mapping: &Grown) -> Vec<Row> {
    let rows = mapping.rows().into_iter();
    rows.filter(|(key, _)| key[0] == 2).collect()
}

#[test]
fn a_copy_of_the_input_teaches_no_connection() {
    let (centres, mut stream) = concepts(3, 61);
    let mut mapping = grown();
    arrive(&mut mapping, &centres, 0, &[1], &mut stream, 40);
    arrive(&mut mapping, &centres, 1, &[2], &mut stream, 40);
    let restarted = Grown::restore(&mapping.save()).expect("restores");
    let before = connections(&restarted);
    assert!(!before.is_empty(), "the far concepts are connected");
    let mut again = restarted;
    let item = member(&centres[0], &mut stream);
    for _ in 0..20 {
        again.learn(&Event {
            input: &item,
            context: &[],
            used: &[item.as_slice()],
        });
    }
    assert_eq!(
        connections(&again),
        before,
        "a copy of the input: nothing taught, nothing decays"
    );
}

#[test]
fn what_arrives_together_wires_both_ways() {
    let (centres, mut stream) = concepts(4, 62);
    let mut mapping = grown();
    arrive(&mut mapping, &centres, 0, &[1], &mut stream, 60);
    arrive(&mut mapping, &centres, 2, &[3], &mut stream, 60);
    let probe = member(&centres[1], &mut stream);
    let related = mapping
        .relation(&probe, &[])
        .expect("valid")
        .expect("something related");
    let (toward, away) = (cosine(&related, &centres[0]), cosine(&related, &centres[2]));
    assert!(
        toward > away + 0.1,
        "B, only ever used, relates to A: {toward} vs {away}"
    );
}

#[test]
fn a_unit_that_many_inputs_lead_to_counts_for_less() {
    let (centres, mut stream) = concepts(8, 63);
    let mut mapping = grown();
    for _ in 0..30 {
        arrive(&mut mapping, &centres, 0, &[1, 2], &mut stream, 1);
        for other in 3..8 {
            arrive(&mut mapping, &centres, other, &[2], &mut stream, 1);
        }
        // Every concept as often as the hub, so the centre favours none.
        for alone in [0, 1, 3, 4, 5, 6, 7] {
            arrive(&mut mapping, &centres, alone, &[], &mut stream, 5);
        }
    }
    let probe = member(&centres[0], &mut stream);
    let readout = mapping.readout(&probe, &[]).expect("valid");
    let (partner, hub) = (cosine(&readout, &centres[1]), cosine(&readout, &centres[2]));
    assert!(
        partner > hub + 0.1,
        "the partner over the hub: {partner} vs {hub}"
    );
}

/// The feed-forward (kind 2) and recurrence (kind 3) rows.
fn learned(mapping: &Grown) -> Vec<Row> {
    let rows = mapping.rows().into_iter();
    rows.filter(|(key, _)| key[0] == 2 || key[0] == 3).collect()
}

/// A stranger (at likeness under `RHO_NEAR` to every unit, so no unit covers
/// it or lies near it) arriving with a member of a taught concept, or of a
/// concept with a unit and no row yet, leaves every row bit for bit as it was
/// and creates none.
#[test]
fn an_input_near_no_unit_weakens_nothing() {
    let (centres, mut stream) = concepts(5, 64);
    let mut mapping = grown();
    arrive(&mut mapping, &centres, 0, &[1], &mut stream, 30);
    arrive(&mut mapping, &centres, 2, &[3], &mut stream, 30);
    arrive(&mut mapping, &centres, 4, &[], &mut stream, 12);
    let before = learned(&mapping);
    assert!(!before.is_empty(), "the concepts are connected");
    for turn in 0..20 {
        let stranger = vector(&mut stream);
        let used = member(&centres[[0, 4][turn % 2]], &mut stream);
        let likeness = mapping.likeness_to_live(&stranger);
        assert!(
            likeness < RHO_NEAR,
            "stranger {turn} near a unit: {likeness}"
        );
        mapping.learn(&Event {
            input: &stranger,
            context: &[],
            used: &[used.as_slice()],
        });
    }
    assert_eq!(learned(&mapping), before, "no row decayed, none created");
}

/// Context is a set: even repeated ordered context must not teach recurrence.
#[test]
fn context_never_teaches_temporal_recurrence() {
    let (centres, mut stream) = concepts(3, 65);
    let mut mapping = grown();
    let event = |mapping: &mut Grown, context: [Vec<f32>; 2], input: Vec<f32>| {
        let context = [context[0].as_slice(), context[1].as_slice()];
        mapping.learn(&Event {
            input: &input,
            context: &context,
            used: &[],
        });
    };
    for _ in 0..30 {
        let [a, b, c] = [0, 1, 2].map(|k| member(&centres[k], &mut stream));
        event(&mut mapping, [a, b], c);
    }
    let recurrence = |m: &Grown| -> Vec<Row> {
        let rows = m.rows().into_iter();
        rows.filter(|(key, _)| key[0] == 3).collect()
    };
    let before = recurrence(&mapping);
    assert!(
        before.is_empty(),
        "temporal sequence learning belongs to L4"
    );
    // One stranger, again and again: one input, so it never gathers a unit
    // (distinct random strangers share the direction away from the centre
    // and can found one).
    let stranger = vector(&mut stream);
    for _ in 0..20 {
        let [a, c] = [0, 2].map(|k| member(&centres[k], &mut stream));
        event(&mut mapping, [a, stranger.clone()], c);
    }
    let covered = mapping.likeness_to_live(&stranger);
    assert!(covered < 0.5, "the stranger stays uncovered: {covered}");
    assert_eq!(recurrence(&mapping), before, "no recurrence decayed");
}

/// Two concepts on the same side of the centre (cosine 0.8 between their
/// centres, about 0.5 once the centre of the space is taken off), taught
/// together, and two far ones taught alone: `sparse`'s cells learn the pair
/// (under the rule before, which taught only what lay on the other side of
/// the centre from the input, no event here taught a cell).
#[test]
fn sparse_learns_from_a_partner_on_the_inputs_own_side() {
    let mut stream = Stream::new(66, 66);
    let mut mapping = sparse();
    let cells = |m: &crate::v2::mapping::sparse::Sparse| -> Vec<Row> {
        let rows = m.rows().into_iter();
        rows.filter(|(key, _)| key[0] == 3).collect()
    };
    let fresh = cells(&mapping);
    let near = |second: usize| -> Vec<f32> {
        let at = |d: usize| [2.0, 0.0][usize::from(d != 0)] + f32::from(u8::from(d == second));
        let values: Vec<f32> = (0..DIMENSIONS).map(at).collect();
        let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
        values.iter().map(|v| v / length).collect()
    };
    let (a, b) = (near(1), near(2));
    let far = |k: usize| -> Vec<f32> {
        (0..DIMENSIONS)
            .map(|d| f32::from(u8::from(d == k)))
            .collect()
    };
    for _ in 0..30 {
        let (x, y) = (member(&a, &mut stream), member(&b, &mut stream));
        mapping.learn(&Event {
            input: &y,
            context: &[],
            used: &[x.as_slice()],
        });
        for k in [5, 6] {
            let alone = member(&far(k), &mut stream);
            mapping.learn(&Event {
                input: &alone,
                context: &[],
                used: &[],
            });
        }
    }
    assert_ne!(cells(&mapping), fresh, "the cells learned the pair");
}
