//! Frozen synthetic development experiments, not semantic/final qualification.
//! Labels are planted before sampling vectors; all variants see the same vectors.
use super::{grown, member, sparse, vector};
use crate::v2::mapping::{Event, Mapping, Stream};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeSet;

const SCENES: u64 = 12;
const PAIRS: usize = 4;
const ROUNDS: usize = 60;

#[derive(Default, Debug, Serialize)]
struct Scores {
    queries: usize,
    answered: usize,
    hits: usize,
    forbidden: usize,
    false_answers: usize,
    published_units: usize,
}

fn observe<M: Mapping>(m: &mut M, input: &[f32], used: Option<&[f32]>) {
    let used: Vec<&[f32]> = used.into_iter().collect();
    m.learn(&Event {
        input,
        context: &[],
        used: &used,
    });
}

fn fingerprint(vector: &[f32]) -> Vec<u32> {
    vector.iter().map(|v| v.to_bits()).collect()
}

fn batch(centres: &[Vec<f32>], rng: &mut Stream, seen: &mut BTreeSet<Vec<u32>>) -> Vec<Vec<f32>> {
    let values: Vec<_> = centres.iter().map(|c| member(c, rng)).collect();
    for value in &values {
        assert!(seen.insert(fingerprint(value)));
    }
    values
}

fn teach<M: Mapping>(models: &mut [M; 3], values: &[Vec<f32>], order: &[usize]) {
    for source in 0..PAIRS {
        observe(
            &mut models[0],
            &values[source],
            Some(&values[PAIRS + source]),
        );
        observe(&mut models[1], &values[source], None);
        observe(&mut models[1], &values[PAIRS + source], None);
        observe(
            &mut models[2],
            &values[source],
            Some(&values[PAIRS + order[source]]),
        );
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn rank(direction: Option<Vec<f32>>, candidates: &[Vec<f32>]) -> Option<usize> {
    let direction = direction?;
    (0..candidates.len()).max_by(|&a, &b| {
        dot(&direction, &candidates[a])
            .total_cmp(&dot(&direction, &candidates[b]))
            .then(b.cmp(&a))
    })
}

fn checked_relation<M: Mapping>(m: &M, restored: &M, query: &[f32]) -> Option<Vec<f32>> {
    let answer = m.relation(query, &[]).unwrap();
    assert_eq!(
        answer,
        m.relation(query, &[]).unwrap(),
        "read is deterministic"
    );
    assert_eq!(
        answer,
        restored.relation(query, &[]).unwrap(),
        "published state survives restore"
    );
    answer
}

fn evaluate<M: Mapping>(
    m: &M,
    centres: &[Vec<f32>],
    seed: u64,
    seen: &BTreeSet<Vec<u32>>,
) -> Scores {
    let saved = m.save();
    let restored = M::restore(&saved).unwrap();
    let mut rng = Stream::new(seed, 0x7175657279);
    let mut score = Scores {
        published_units: m.size().units,
        ..Default::default()
    };
    for round in 0..32 {
        let source = round % PAIRS;
        let query = member(&centres[source], &mut rng);
        let candidates: Vec<_> = centres[PAIRS..]
            .iter()
            .map(|c| member(c, &mut rng))
            .collect();
        assert!(!seen.contains(&fingerprint(&query)));
        assert!(candidates.iter().all(|c| !seen.contains(&fingerprint(c))));
        let answer = rank(checked_relation(m, &restored, &query), &candidates);
        score.queries += 1;
        score.answered += usize::from(answer.is_some());
        score.hits += usize::from(answer == Some(source));
    }
    for _ in 0..8 {
        let stranger = vector(&mut rng);
        score.forbidden += 1;
        score.false_answers += usize::from(checked_relation(m, &restored, &stranger).is_some());
    }
    assert_eq!(m.save(), saved, "recall never reinforces the model");
    score
}

fn scene<M: Mapping>(make: &impl Fn() -> M, seed: u64) -> [Scores; 3] {
    let mut rng = Stream::new(seed, 0x747261696e);
    let centres: Vec<_> = (0..2 * PAIRS).map(|_| vector(&mut rng)).collect();
    let mut seen = BTreeSet::new();
    let mut warm = make();
    for _ in 0..20 {
        for input in batch(&centres, &mut rng, &mut seen) {
            observe(&mut warm, &input, None);
        }
    }
    let saved = warm.save();
    let mut models = std::array::from_fn(|_| M::restore(&saved).unwrap());
    let mut shuffle = Stream::new(seed, 0x73687566666c65);
    for _ in 0..ROUNDS {
        let values = batch(&centres, &mut rng, &mut seen);
        let mut order: Vec<_> = (0..PAIRS).collect();
        shuffle.shuffle(&mut order);
        teach(&mut models, &values, &order);
    }
    models
        .each_ref()
        .map(|m| evaluate(m, &centres, seed, &seen))
}

fn experiment<M: Mapping>(name: &str, make: impl Fn() -> M) {
    let mut improved = 0;
    let (mut hits, mut answered, mut queries, mut false_answers, mut forbidden) = (0, 0, 0, 0, 0);
    for seed in 1..=SCENES {
        let [trained, unassociated, shuffled] = scene(&make, seed);
        improved += usize::from(trained.hits > unassociated.hits && trained.hits > shuffled.hits);
        hits += trained.hits;
        answered += trained.answered;
        queries += trained.queries;
        false_answers += trained.false_answers;
        forbidden += trained.forbidden;
        println!(
            "MFN_LEARNING {}",
            json!({"layer": name, "seed": seed, "qualified": false,
            "trained": trained, "unassociated": unassociated, "shuffled": shuffled})
        );
    }
    assert!(
        improved >= 10,
        "fewer than 10/12 paired scene wins: {improved}"
    );
    assert!(
        hits * 100 >= answered * 95 && answered * 4 >= queries * 3,
        "precision/coverage point gate: {hits}/{answered}, {answered}/{queries}"
    );
    assert!(
        false_answers * 20 <= forbidden,
        "stranger false answers: {false_answers}/{forbidden}"
    );
}

#[test]
#[ignore = "explicit development experiment, not a final quality split"]
fn grown_learning_control() {
    experiment("l2-grown", grown);
}

#[test]
#[ignore = "explicit development experiment, not a final quality split"]
fn sparse_learning_control() {
    experiment("l2-sparse", sparse);
}
