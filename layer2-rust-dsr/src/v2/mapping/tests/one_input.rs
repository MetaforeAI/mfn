//! No published unit is one input. What layer 2 answers (`direction`,
//! `code`, `activate`) rests on at least `PUBLISH_AFTER` inputs that each
//! really shaped it; a cluster of near inputs still publishes its centroid.
use super::published::Centred;
use super::traffic::{traffic, Traffic};
use super::{grown, member, sparse, vector};
use crate::v2::mapping::provisional::PUBLISH_AFTER;
use crate::v2::mapping::recent::{CLOSE, CLOSE_SPREAD, RECENT_INPUTS, SAME_INPUT};
use crate::v2::mapping::{Codes, Mapping, MappingError, Stream};

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (na * nb)
}

/// Every published direction (ids below `bound`).
fn directions<M: Codes>(mapping: &M, bound: u32) -> Vec<(u32, Vec<f32>)> {
    (0..bound)
        .filter_map(|unit| mapping.direction(unit).map(|d| (unit, d)))
        .collect()
}

/// The contract's bound: no direction is published (or served anew,
/// rendered by a new centre) while it is within cosine `CLOSE` of one of
/// the last `RECENT_INPUTS` distinct inputs (near copies, at cosine
/// `SAME_INPUT` or closer, are one input) unless at least `PUBLISH_AFTER`
/// of them lie within `CLOSE_SPREAD` of that closeness.
///
/// The last `RECENT_INPUTS` distinct inputs of `taught`, near copies once
/// (the one first seen standing for its copies), most recent last.
fn recent<'a>(taught: &[&'a [f32]]) -> Vec<&'a [f32]> {
    let mut out: Vec<&[f32]> = Vec::new();
    for &input in taught {
        let same = out
            .iter()
            .position(|seen| cosine(seen, input) >= SAME_INPUT);
        let kept = same.map_or(input, |at| out.remove(at));
        out.push(kept);
        if out.len() > RECENT_INPUTS {
            out.remove(0);
        }
    }
    out
}

/// The `shown` directions that break the bound against `inputs`,
/// described, and the closest any of them comes to an input that fewer
/// than `PUBLISH_AFTER` inputs lie within `CLOSE_SPREAD` of.
fn breaches_of(shown: &[(u32, Vec<f32>)], inputs: &[&[f32]]) -> (Vec<String>, f32) {
    let (mut found, mut few) = (Vec::new(), f32::MIN);
    for (unit, direction) in shown {
        let near: Vec<f32> = inputs.iter().map(|x| cosine(direction, x)).collect();
        let nearest = near.iter().copied().fold(f32::MIN, f32::max);
        let company = near
            .iter()
            .filter(|&&c| c >= nearest - CLOSE_SPREAD)
            .count();
        if nearest > CLOSE && company < PUBLISH_AFTER {
            found.push(format!(
                "unit {unit}: nearest {nearest:.4}, {company} within"
            ));
        }
        if company < PUBLISH_AFTER {
            few = few.max(nearest);
        }
    }
    (found, few)
}

/// Every published direction of `mapping` against `inputs`.
fn breaches<M: Codes>(mapping: &M, inputs: &[&[f32]]) -> (Vec<String>, f32) {
    breaches_of(&directions(mapping, 4096), inputs)
}

/// Every unit a code names is published (has a direction).
fn codes_name_published<M: Codes>(mapping: &M, traffic: &Traffic) -> bool {
    traffic.seen.iter().all(|(embedding, _)| {
        let code = mapping.code(embedding).expect("a valid input");
        code.iter()
            .all(|&(unit, _)| mapping.direction(unit).is_some())
    })
}

/// After every learn of every seed's traffic: nothing served anew breaks
/// the bound, and codes name only published units. Returns how many directions were published at
/// the ends, and the closest any published direction came to an input
/// fewer than `PUBLISH_AFTER` lay near.
fn holds_under_traffic<M: Centred>(make: impl Fn() -> M, name: &str) -> (usize, f32) {
    let (mut published, mut few) = (0, f32::MIN);
    for seed in 0..SEEDS {
        let traffic = traffic(seed);
        let mut mapping = make();
        let mut before = served(&mapping);
        for at in 0..traffic.learns.len() {
            traffic.teach(&mut mapping, at);
            let now = served(&mapping);
            let changed: Vec<(u32, Vec<f32>)> = now
                .iter()
                .filter(|d| !before.contains(d))
                .cloned()
                .collect();
            let (found, closest) = breaches_of(&changed, &recent(&traffic.taught(at)));
            let shapes = &traffic.shapes;
            assert!(
                found.is_empty(),
                "{name} seed {seed} learn {at} {shapes:?}: {found:?}"
            );
            (few, before) = (few.max(closest), now);
        }
        assert!(
            codes_name_published(&mapping, &traffic),
            "{name} seed {seed}"
        );
        published += directions(&mapping, 4096).len();
    }
    (published, few)
}

/// What a mapping serves: its published directions and (as unit
/// `u32::MAX`) its published centre's mean when it has one.
fn served<M: Centred>(mapping: &M) -> Vec<(u32, Vec<f32>)> {
    let mut out = directions(mapping, 4096);
    if mapping.mean().iter().any(|&v| v != 0.0) {
        out.push((u32::MAX, mapping.mean().to_vec()));
    }
    out
}

const SEEDS: u64 = 120;

#[test]
fn no_published_unit_is_one_input_under_any_traffic() {
    let (grown_published, grown_few) = holds_under_traffic(grown, "grown");
    let (sparse_published, sparse_few) = holds_under_traffic(sparse, "sparse");
    println!(
        "REPORT published grown {grown_published} sparse {sparse_published}; closest to an \
         input fewer than 4 lie near: grown {grown_few:.4} sparse {sparse_few:.4}"
    );
    assert!(
        grown_published > SEEDS as usize,
        "grown publishes: {grown_published}"
    );
}

/// What the engine sends for memory `k`: input its embedding, used the (at
/// most three) memories before it, no context.
fn arrive<M: Mapping>(mapping: &mut M, memories: &[Vec<f32>], k: usize) {
    let from = k.saturating_sub(3);
    let used: Vec<&[f32]> = memories[from..k].iter().map(Vec::as_slice).collect();
    mapping.learn(&crate::v2::mapping::Event {
        input: &memories[k],
        context: &[],
        used: &used,
    });
}

fn alone<M: Mapping>(mapping: &mut M, input: &[f32]) {
    mapping.learn(&crate::v2::mapping::Event {
        input,
        context: &[],
        used: &[],
    });
}

/// `memories` as the inputs taught (each a memory), in order.
fn as_seen(memories: &[Vec<f32>]) -> Vec<&[f32]> {
    recent(&memories.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

/// Eight unrelated memories arriving as the engine sends them: before,
/// units published after a memory won its own unit twice and gravity
/// moved it by about 1e-3 pointed at that one memory (cosine 0.998).
#[test]
fn unrelated_memories_arriving_publish_no_unit_that_is_one_of_them() {
    let mut stream = Stream::new(5, 5);
    let memories: Vec<Vec<f32>> = (0..8).map(|_| vector(&mut stream)).collect();
    let (mut grown, mut sparse) = (grown(), sparse());
    for k in 0..memories.len() {
        arrive(&mut grown, &memories, k);
        arrive(&mut sparse, &memories, k);
        assert_eq!(
            breaches(&grown, &as_seen(&memories[..=k])).0,
            Vec::<String>::new(),
            "grown {k}"
        );
        assert_eq!(
            breaches(&sparse, &as_seen(&memories[..=k])).0,
            Vec::<String>::new(),
            "sparse {k}"
        );
    }
    for (unit, direction) in directions(&grown, 64) {
        let nearest = memories.iter().map(|m| cosine(&direction, m));
        let nearest = nearest.fold(f32::MIN, f32::max);
        assert!(nearest < CLOSE, "unit {unit} at {nearest} of one memory");
    }
}

/// Fifteen memories of three concepts and one unlike all of them,
/// arriving: each concept's centroid is published, the lone memory is not.
#[test]
fn an_isolated_memory_among_clustered_ones_is_not_published_its_concepts_are() {
    let mut stream = Stream::new(21, 21);
    let centres: Vec<Vec<f32>> = (0..3).map(|_| vector(&mut stream)).collect();
    let mut memories: Vec<Vec<f32>> = Vec::new();
    for round in 0..5 {
        for centre in &centres {
            memories.push(member(centre, &mut stream));
        }
        if round == 1 {
            memories.push(vector(&mut stream));
        }
    }
    let isolated = memories[6].clone();
    let mut mapping = grown();
    for k in 0..memories.len() {
        arrive(&mut mapping, &memories, k);
    }
    assert_eq!(
        breaches(&mapping, &as_seen(&memories)).0,
        Vec::<String>::new()
    );
    let published = directions(&mapping, 64);
    for (unit, direction) in &published {
        let at = cosine(direction, &isolated);
        assert!(at < 0.5, "unit {unit} at {at} of the isolated memory");
    }
    for centre in &centres {
        let best = published.iter().map(|(_, d)| cosine(d, centre));
        let best = best.fold(f32::MIN, f32::max);
        assert!(best > CLOSE, "a concept's centroid is published: {best}");
    }
}

/// One unrelated memory, then four copies of one embedding that differ in
/// their last bits: no published direction is that embedding.
#[test]
fn bit_copies_of_one_embedding_publish_no_unit_that_is_it() {
    let mut stream = Stream::new(13, 13);
    let one = vector(&mut stream);
    let other = vector(&mut stream);
    let copies: Vec<Vec<f32>> = (0..4u32)
        .map(|n| {
            let mut copy = one.clone();
            let at = n as usize % copy.len();
            copy[at] = f32::from_bits(copy[at].to_bits() ^ (n + 1));
            copy
        })
        .collect();
    let check = |directions: Vec<(u32, Vec<f32>)>, name: &str| {
        for (unit, direction) in directions {
            let at = cosine(&direction, &one);
            assert!(
                at < CLOSE,
                "{name} unit {unit} at {at} of the copied embedding"
            );
        }
    };
    let (mut grown, mut sparse) = (grown(), sparse());
    for input in std::iter::once(&other).chain(&copies) {
        alone(&mut grown, input);
        alone(&mut sparse, input);
    }
    assert_eq!(grown.size().units, 0, "nothing but one place was learned");
    check(directions(&grown, 64), "grown");
    check(directions(&sparse, 64), "sparse");
}

/// A cluster of near inputs (members of one concept) still publishes its
/// centroid: a pattern, closer to the concept than to any one member.
#[test]
fn a_cluster_of_near_inputs_publishes_its_centroid() {
    let mut stream = Stream::new(61, 61);
    let centres: Vec<Vec<f32>> = (0..2).map(|_| vector(&mut stream)).collect();
    let memories: Vec<Vec<f32>> = (0..16)
        .map(|k| member(&centres[k % 2], &mut stream))
        .collect();
    let mut mapping = grown();
    for k in 0..memories.len() {
        arrive(&mut mapping, &memories, k);
    }
    for centre in &centres {
        let published = directions(&mapping, 64);
        let found = published.iter().any(|(_, direction)| {
            let to_centre = cosine(direction, centre);
            let to_member = memories.iter().map(|m| cosine(direction, m));
            to_centre > to_member.fold(f32::MIN, f32::max) && to_centre > CLOSE
        });
        assert!(found, "a centroid nearer its concept than any member");
    }
}

/// A state saved before shares (grown 5, sparse 2) may hold a vector that
/// is one input, one saved before repeats and copies counted once (grown 6,
/// sparse 3) a centre that is one memory, and one saved before a unit was
/// born only from 4 alike inputs (grown 7) a unit that one input founded:
/// refused.
#[test]
fn a_state_saved_before_shares_is_refused() {
    for older in [5u16, 6, 7, 8] {
        let mut saved = grown().save();
        saved[8..10].copy_from_slice(&older.to_le_bytes());
        let refused = crate::v2::mapping::grown::Grown::restore(&saved);
        assert_eq!(
            refused.unwrap_err(),
            MappingError::UnsupportedVersion(older)
        );
    }
    for older in [2u16, 3] {
        let mut saved = sparse().save();
        saved[8..10].copy_from_slice(&older.to_le_bytes());
        let refused = crate::v2::mapping::sparse::Sparse::restore(&saved);
        assert_eq!(
            refused.unwrap_err(),
            MappingError::UnsupportedVersion(older)
        );
    }
}
