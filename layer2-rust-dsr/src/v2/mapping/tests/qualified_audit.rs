//! Approved-plan counterexamples. Opt in with `--ignored qualified_audit`.
//! These exercise production mappings; synthetic vectors are correctness fixtures,
//! never held-out semantic-quality evidence.
use super::{grown, member, DIMENSIONS};
use crate::v2::mapping::{grown::Grown, rows::RowShape, Event, Mapping, Stream};
use serde_json::json;

fn axis(index: usize) -> Vec<f32> {
    (0..DIMENSIONS)
        .map(|d| f32::from(u8::from(d == index)))
        .collect()
}

fn learn_alone(mapping: &mut Grown, input: &[f32]) {
    mapping.learn(&Event {
        input,
        context: &[],
        used: &[],
    });
}

fn report(case: &str, actual: serde_json::Value, expected: serde_json::Value, passed: bool) {
    println!(
        "MFN_AUDIT {}",
        json!({"case": case, "actual": actual,
        "expected": expected, "passed": passed})
    );
    assert!(passed, "approved-plan counterexample: {case}");
}

#[test]
fn qualified_audit_context_does_not_erase_arrival_relation() {
    let mut mapping = grown();
    let mut stream = Stream::new(6201, 6201);
    for _ in 0..60 {
        for pair in [[0, 1], [2, 3]] {
            let [a, b] = pair.map(|i| member(&axis(i), &mut stream));
            mapping.learn(&Event {
                input: &a,
                context: &[],
                used: &[&b],
            });
        }
    }
    let input = member(&axis(0), &mut stream);
    let context = member(&axis(2), &mut stream);
    let partner = |direction: Option<Vec<f32>>| {
        direction.and_then(|values| {
            values
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(i, _)| i)
        })
    };
    assert_eq!(
        partner(mapping.relation(&input, &[]).unwrap()),
        Some(1),
        "fixture learned A/B"
    );
    let actual = partner(mapping.relation(&input, &[&context]).unwrap());
    report(
        "l2-context-namespace",
        json!(actual),
        json!(1),
        actual == Some(1),
    );
}

#[test]
fn qualified_audit_restart_preserves_provisional_learning() {
    let mut continuous = grown();
    let mut stream = Stream::new(6202, 6202);
    let mut held = Vec::new();
    for _ in 0..3 {
        for concept in 0..3 {
            let input = member(&axis(concept), &mut stream);
            learn_alone(&mut continuous, &input);
            held.push(input);
        }
    }
    let saved = continuous.save();
    let mut restarted = Grown::restore(&saved).unwrap();
    let refs: Vec<&[f32]> = held.iter().map(Vec::as_slice).collect();
    assert_eq!(restarted.warm_embeddings(&refs), refs.len());
    assert_eq!(restarted.save(), saved, "warm-up stays trace-free");
    assert_eq!(restarted.learned_events(), continuous.learned_events());
    assert_eq!(restarted.connections(), 0, "no relations double-counted");
    for concept in 0..3 {
        let input = member(&axis(concept), &mut stream);
        learn_alone(&mut continuous, &input);
        learn_alone(&mut restarted, &input);
    }
    let (expected, actual) = (continuous.size().units, restarted.size().units);
    assert!(
        expected > 0,
        "fixture must form a concept without the restart"
    );
    report(
        "l2-provisional-restart",
        json!(actual),
        json!(expected),
        actual >= expected && actual > 0,
    );
}
