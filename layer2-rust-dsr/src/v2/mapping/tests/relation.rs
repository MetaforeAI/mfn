//! The relation readout: what the input is related to by use, the input's
//! own winning units left out. It points at the partner concept and away
//! from the input's own, is none when nothing related is learned, is read
//! only and deterministic, and leaves the saved state and the existing
//! readout exactly as they were.
use super::{bits, grown, member, sparse, vector, Events, DIMENSIONS};
use crate::v2::mapping::grown::CONTEXT_SUPPORT;
use crate::v2::mapping::{Event, Mapping, MappingError, RelationMode, Stream};

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let length = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (length(a) * length(b))
}

/// Three far-apart concepts P, Q and R; members of P and Q are used
/// together `turns` times (a P input, a P and a Q member used), R never.
struct Concepts {
    centres: [Vec<f32>; 3],
    stream: Stream,
}

impl Concepts {
    fn new(seed: u64) -> Self {
        let mut stream = Stream::new(seed, seed);
        let centres = [(); 3].map(|()| vector(&mut stream));
        Self { centres, stream }
    }

    fn member(&mut self, concept: usize) -> Vec<f32> {
        member(&self.centres[concept].clone(), &mut self.stream)
    }

    fn teach<M: Mapping>(&mut self, mapping: &mut M, turns: usize) {
        for _ in 0..turns {
            let [input, used_p, used_q, other] = [0, 0, 1, 2].map(|concept| self.member(concept));
            // R is seen (its own turn, nothing used with it) but never with P.
            mapping.learn(&Event {
                input: &other,
                context: &[],
                used: &[],
            });
            mapping.learn(&Event {
                input: &input,
                context: &[],
                used: &[used_p.as_slice(), used_q.as_slice()],
            });
        }
    }
}

fn points_at_the_partner<M: Mapping>(mut mapping: M) {
    let mut concepts = Concepts::new(41);
    concepts.teach(&mut mapping, 60);
    let probe = concepts.member(0);
    let evidence = mapping
        .relation_evidence(&probe, &[])
        .expect("a checked call");
    assert_eq!(evidence.mode, RelationMode::Covered);
    assert!(evidence.support >= 40, "support {}", evidence.support);
    assert!(evidence.strength.is_finite() && evidence.strength > 0.0);
    let related = evidence.related.expect("P has a learned relation");
    let [p, q, r] = [0, 1, 2].map(|concept| cosine(&related, &concepts.centres[concept]));
    assert!(
        q > p,
        "nearer the partner Q ({q}) than the input's own P ({p})"
    );
    assert!(
        q > r,
        "nearer the partner Q ({q}) than the unrelated R ({r})"
    );
    let length = related.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!((length - 1.0).abs() < 1e-5, "unit length");
    // The existing readout still carries the input's own code: it stays
    // nearer P than the relation readout does.
    let readout = mapping.readout(&probe, &[]).expect("checked");
    assert!(cosine(&readout, &concepts.centres[0]) > p);
}

#[test]
fn grown_relation_points_at_the_partner_concept() {
    points_at_the_partner(grown());
}

#[test]
fn sparse_relation_points_at_the_partner_concept() {
    points_at_the_partner(sparse());
}

#[test]
fn an_unlearned_mapping_relates_nothing() {
    let input = vec![0.5f32; DIMENSIONS];
    let grown_ev = grown().relation_evidence(&input, &[]).expect("checked");
    assert_eq!(grown_ev.related, None);
    assert_eq!(grown_ev.mode, RelationMode::Unlearned);
    assert_eq!((grown_ev.support, grown_ev.strength), (0, 0.0));
    let sparse_ev = sparse().relation_evidence(&input, &[]).expect("checked");
    assert_eq!(sparse_ev.related, None);
    assert_eq!(sparse_ev.mode, RelationMode::Unlearned);
    assert_eq!((sparse_ev.support, sparse_ev.strength), (0, 0.0));
}

/// Inputs seen but never used with anything: units and a centre exist, no
/// relation does.
fn nothing_related_without_use<M: Mapping>(mut mapping: M) {
    let mut concepts = Concepts::new(42);
    for _ in 0..20 {
        let input = concepts.member(0);
        mapping.learn(&Event {
            input: &input,
            context: &[],
            used: &[],
        });
    }
    let probe = concepts.member(0);
    let ev = mapping.relation_evidence(&probe, &[]).expect("checked");
    assert_eq!(ev.related, None);
    assert_eq!(ev.mode, RelationMode::Abstained);
    assert_eq!((ev.support, ev.strength), (0, 0.0));
}

#[test]
fn inputs_never_used_with_anything_relate_nothing() {
    nothing_related_without_use(grown());
    nothing_related_without_use(sparse());
}

/// A P input used only with its own P memories (Q and R seen, nothing used
/// with them): what P leads to is P's own unit, left out, so there is
/// nothing related to read out.
#[test]
fn a_grown_input_used_only_with_itself_relates_nothing() {
    let mut mapping = grown();
    let mut concepts = Concepts::new(43);
    for _ in 0..30 {
        let [input, q, r] = [0, 1, 2].map(|concept| concepts.member(concept));
        for seen in [&q, &r] {
            mapping.learn(&Event {
                input: seen,
                context: &[],
                used: &[],
            });
        }
        mapping.learn(&Event {
            input: &input,
            context: &[],
            used: &[input.as_slice()],
        });
    }
    let probe = concepts.member(0);
    let ev = mapping.relation_evidence(&probe, &[]).expect("checked");
    assert_eq!(ev.related, None);
    assert_eq!(ev.mode, RelationMode::Abstained);
    assert_eq!((ev.support, ev.strength), (0, 0.0));
}

fn axis(index: usize) -> Vec<f32> {
    (0..DIMENSIONS)
        .map(|d| f32::from(u8::from(d == index)))
        .collect()
}

fn teach_context_events(
    mapping: &mut crate::v2::mapping::grown::Grown,
    axes: &[Vec<f32>; 4],
    count: u32,
    stream: &mut Stream,
) {
    for _ in 0..count {
        let [a, c, t] = [0, 2, 3].map(|i| member(&axes[i], stream));
        mapping.learn(&Event {
            input: &a,
            context: &[c.as_slice()],
            used: &[t.as_slice()],
        });
    }
}

#[test]
fn grown_context_mode_requires_support_threshold_and_persists() {
    let mut mapping = grown();
    let mut stream = Stream::new(91, 91);
    let axes = [0, 1, 2, 3].map(axis);
    for _ in 0..6 {
        for centre in &axes {
            let input = member(centre, &mut stream);
            mapping.learn(&Event {
                input: &input,
                context: &[],
                used: &[],
            });
        }
    }
    for _ in 0..8 {
        let (a, b) = (member(&axes[0], &mut stream), member(&axes[1], &mut stream));
        mapping.learn(&Event {
            input: &a,
            context: &[],
            used: &[b.as_slice()],
        });
    }
    let (probe, ctx) = (member(&axes[0], &mut stream), member(&axes[2], &mut stream));
    let base = mapping.relation_evidence(&probe, &[]).expect("checked");
    assert_eq!(base.mode, RelationMode::Covered);
    assert!(base.support >= 8 && base.strength > 0.0);
    teach_context_events(&mut mapping, &axes, 1, &mut stream);
    let noise = mapping
        .relation_evidence(&probe, &[ctx.as_slice()])
        .expect("checked");
    assert_eq!(noise.mode, RelationMode::Covered);
    let dir = noise.related.as_deref().expect("fallback direction");
    assert!(cosine(dir, &axes[1]) > cosine(dir, &axes[3]));
    teach_context_events(&mut mapping, &axes, CONTEXT_SUPPORT - 1, &mut stream);
    let contextual = mapping
        .relation_evidence(&probe, &[ctx.as_slice()])
        .expect("checked");
    assert_eq!(contextual.mode, RelationMode::Contextual);
    assert!(contextual.support >= CONTEXT_SUPPORT && contextual.strength > 0.0);
    let restored = crate::v2::mapping::grown::Grown::restore(&mapping.save()).expect("restore");
    assert_eq!(
        restored
            .relation_evidence(&probe, &[ctx.as_slice()])
            .expect("checked"),
        contextual
    );
}

fn read_only_and_deterministic<M: Mapping>(make: impl Fn() -> M) {
    let (mut first, mut second) = (make(), make());
    Events::new(120, 31).teach(&mut first);
    Events::new(120, 31).teach(&mut second);
    let saved = first.save();
    let mut stream = Stream::new(31, 31);
    for _ in 0..10 {
        let (input, item) = (vector(&mut stream), vector(&mut stream));
        let context = [item.as_slice()];
        let readout = first.readout(&input, &context).expect("checked");
        let one = first.relation(&input, &context).expect("checked");
        let two = second.relation(&input, &context).expect("checked");
        assert_eq!(one.as_deref().map(bits), two.as_deref().map(bits));
        let restored = M::restore(&saved).expect("restores");
        let again = restored.relation(&input, &context).expect("checked");
        assert_eq!(one.as_deref().map(bits), again.as_deref().map(bits));
        assert_eq!(
            bits(&readout),
            bits(&first.readout(&input, &context).unwrap())
        );
    }
    assert_eq!(first.save(), saved, "relation must not change the state");
}

#[test]
fn relations_are_read_only_deterministic_and_restore_exactly() {
    read_only_and_deterministic(grown);
    read_only_and_deterministic(sparse);
}

#[test]
fn relations_refuse_bad_calls() {
    let short = [0.1f32; DIMENSIONS - 1];
    let refused = Err(MappingError::DimensionMismatch {
        expected: DIMENSIONS,
        found: DIMENSIONS - 1,
    });
    assert_eq!(grown().relation(&short, &[]), refused);
    assert_eq!(sparse().relation(&short, &[]), refused);
    let zero = [0.0f32; DIMENSIONS];
    assert_eq!(grown().relation(&zero, &[]), Err(MappingError::ZeroLength));
}

#[test]
fn an_oriented_pattern_is_unit_length_and_orthogonal_to_the_centre() {
    use crate::v2::mapping::math::Centre;
    let mut stream = Stream::new(44, 44);
    let mut centre = Centre::new(DIMENSIONS);
    for _ in 0..10 {
        centre.observe(&vector(&mut stream));
    }
    let pattern = centre.orient(vector(&mut stream));
    let along: f32 = pattern.iter().zip(&centre.mean).map(|(a, b)| a * b).sum();
    assert!(along.abs() < 1e-6, "orthogonal to the mean: {along}");
    let length = pattern.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!((length - 1.0).abs() < 1e-5);
    assert_eq!(centre.orient(vec![0.0; DIMENSIONS]), vec![0.0; DIMENSIONS]);
    assert_eq!(
        centre
            .orient(centre.mean.clone())
            .iter()
            .filter(|v| v.abs() > 1e-6)
            .count(),
        0
    );
}
