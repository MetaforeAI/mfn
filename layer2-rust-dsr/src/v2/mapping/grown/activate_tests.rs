use super::super::super::without_own;
use super::super::GrownConfig;
use super::*;

#[test]
fn context_codes_are_a_set_and_empty_codes_back_off() {
    let mut core = Core::new(GrownConfig::for_dimensions(4), 7);
    core.links
        .feed_forward
        .insert((NO_CONTEXT, 0), FeedRow::new(vec![(1, 0.8)], 2));
    let input = vec![(0, 1.0)];
    let empty = core.trace(&[vec![]]);
    assert_eq!(empty, core.trace(&[]));
    assert_eq!(
        core.predict(&empty, &input, 2),
        core.predict(&core.trace(&[]), &input, 2)
    );
    assert!(core.predict(&empty, &input, 2)[1] > 0.0);
    let a = vec![(0, 0.5), (1, 0.5)];
    let b = vec![(2, 1.0)];
    assert_eq!(
        core.trace(&[a.clone(), b.clone()]),
        core.trace(&[b.clone(), a.clone()])
    );
    assert_eq!(
        core.trace(&[a.clone(), b.clone()]),
        core.trace(&[a.clone(), b.clone(), a])
    );
    let c1 = vec![(0, 0.8), (1, 0.6)];
    let c2 = vec![(0, 0.6), (1, 0.8)];
    let merged = core.trace(&[c1.clone(), c2.clone()]);
    assert_eq!(merged, core.trace(&[c2.clone(), c1.clone()]));
    assert_eq!(merged, core.trace(&[c1.clone(), c1, c2]));
    assert!((merged[0].1 - merged[1].1).abs() < 1e-6);
}

/// Units on the first and third axes, each resting on one input (so a
/// cue's likeness to one is its cosine; the centre is still at zero), and
/// a learned row from the first to the second of weight `row` and `support`.
fn two_units(row: f32, support: u32) -> Core {
    let mut core = Core::new(GrownConfig::for_dimensions(4), 7);
    core.units.birth_of(&[1.0, 0.0, 0.0, 0.0], 1, 0, (8, 0));
    core.units.birth_of(&[0.0, 0.0, 1.0, 0.0], 1, 0, (8, 0));
    core.links
        .feed_forward
        .insert((NO_CONTEXT, 0), FeedRow::new(vec![(1, row)], support));
    core
}

/// A unit cue at `cosine` to the first axis and orthogonal to the third.
fn cue_at(cosine: f32) -> [f32; 4] {
    [cosine, 0.0, 0.0, (1.0 - cosine * cosine).sqrt()]
}

#[test]
fn an_uncovered_cue_near_a_unit_answers_with_its_row() {
    let core = two_units(1.0, 3);
    let cue = cue_at(0.3);
    assert!(core.code_of(&cue).is_empty(), "no unit covers the cue");
    let near = core.units.covered_code(&cue, 4, RHO_NEAR);
    assert_eq!(near, vec![(0, 1.0)], "the first unit is near");
    let found = core.related_evidence(&cue, &[]).expect("near answer");
    assert_eq!(found.values, vec![0.0, 1.0]);
    assert_eq!(found.mode, RelationMode::Near);
    assert_eq!(found.support, 3);
    assert!((found.strength - 1.0).abs() < 1e-6);
}

#[test]
fn a_covered_cue_answers_as_before() {
    let core = two_units(0.5, 5);
    let cue = cue_at(0.9);
    let own = core.code_of(&cue);
    assert_eq!(own, vec![(0, 1.0)], "the first unit covers the cue");
    let before = without_own(core.predict(&core.trace(&[]), &own, 2), &own);
    assert_eq!(before, Some(vec![0.0, 0.5]));
    let found = core.related_evidence(&cue, &[]).expect("covered answer");
    assert_eq!(Some(found.values), before);
    assert_eq!(found.mode, RelationMode::Covered);
    assert_eq!(found.support, 5);
    assert!((found.strength - 0.5).abs() < 1e-6);
}

#[test]
fn a_cue_near_no_unit_answers_nothing() {
    let core = two_units(1.0, 2);
    let cue = cue_at(0.05);
    assert!(core.units.covered_code(&cue, 4, RHO_NEAR).is_empty());
    assert_eq!(core.related_evidence(&cue, &[]), None);
}

#[test]
fn a_weak_near_answer_is_none_and_a_strong_one_is_given() {
    let cue = cue_at(0.3);
    assert!(two_units(0.05, 2).code_of(&cue).is_empty(), "read near");
    assert_eq!(
        two_units(0.05, 2).related_evidence(&cue, &[]),
        None,
        "under"
    );
    let strong = two_units(NEAR_FOCUSED_MIN, 2)
        .related_evidence(&cue, &[])
        .expect("at the floor");
    assert_eq!(strong.values, vec![0.0, NEAR_FOCUSED_MIN]);
    assert_eq!(strong.mode, RelationMode::Near);
    assert!((strong.input_cosine - 0.3).abs() < 1e-6);
    let clean = two_units(0.7, 4)
        .related_evidence(&cue, &[])
        .expect("clean Hebbian row below 1.0");
    assert_eq!(clean.values, vec![0.0, 0.7]);
    assert_eq!(clean.support, 4);
    assert!((clean.strength - 0.7).abs() < 1e-6);
}

#[test]
fn a_covered_cue_answers_whatever_its_strength() {
    let core = two_units(0.01, 1);
    let cue = cue_at(0.9);
    assert_eq!(core.code_of(&cue), vec![(0, 1.0)], "covered");
    let found = core.related_evidence(&cue, &[]).expect("covered");
    assert_eq!(found.values, vec![0.0, 0.01]);
    assert_eq!(found.mode, RelationMode::Covered);
    assert_eq!(found.support, 1);
    assert!(found.strength > 0.0);
}

#[test]
fn specificity_counts_unconditional_rows_only_and_skips_self_entries() {
    let mut core = Core::new(GrownConfig::for_dimensions(6), 7);
    for axis in 0..5 {
        let mut dir = [0.0f32; 6];
        dir[axis] = 1.0;
        core.units.birth_of(&dir, 1, 0, (8, 0));
    }
    core.links.feed_forward.insert(
        (NO_CONTEXT, 0),
        FeedRow::new(vec![(0, 0.5), (1, 0.412), (2, 0.588)], 6),
    );
    core.links
        .feed_forward
        .insert((NO_CONTEXT, 1), FeedRow::new(vec![(0, 0.9)], 4));
    core.links
        .feed_forward
        .insert((3, 0), FeedRow::new(vec![(2, 1.0)], 5));
    core.links
        .feed_forward
        .insert((4, 0), FeedRow::new(vec![(2, 1.0)], 5));
    let cue_a = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let found = core.related_evidence(&cue_a, &[]).expect("related");
    assert!(found.values[2] > found.values[1], "{:?}", found.values);
    assert!((found.values[2] - 0.588).abs() < 1e-5);
    assert!((found.values[1] - 0.412).abs() < 1e-5);
    assert_eq!(found.mode, RelationMode::Covered);
    assert_eq!(found.support, 6);
    let cue_b = [0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    let from_b = core.related_evidence(&cue_b, &[]).expect("related");
    assert!((from_b.values[0] - 0.9).abs() < 1e-5, "{:?}", from_b.values);
}

#[test]
fn contextual_row_blends_only_once_support_meets_threshold() {
    let mut core = Core::new(GrownConfig::for_dimensions(4), 7);
    for axis in 0..4 {
        let mut dir = [0.0f32; 4];
        dir[axis] = 1.0;
        core.units.birth_of(&dir, 1, 0, (8, 0));
    }
    let cue_i = [1.0, 0.0, 0.0, 0.0];
    let cue_c = [0.0, 0.0, 0.0, 1.0];
    core.links
        .feed_forward
        .insert((NO_CONTEXT, 0), FeedRow::new(vec![(1, 1.0)], 30));
    for low in [1, CONTEXT_SUPPORT - 1] {
        core.links
            .feed_forward
            .insert((3, 0), FeedRow::new(vec![(2, 0.3)], low));
        let found = core
            .related_evidence(&cue_i, &[cue_c.as_slice()])
            .expect("fallback");
        assert_eq!(found.mode, RelationMode::Covered);
        assert_eq!(found.support, 30);
        assert!((found.values[1] - 1.0).abs() < 1e-5 && found.values[2] == 0.0);
    }
    core.links
        .feed_forward
        .insert((3, 0), FeedRow::new(vec![(2, 1.0)], CONTEXT_SUPPORT));
    let blended = core
        .related_evidence(&cue_i, &[cue_c.as_slice()])
        .expect("contextual blend");
    assert_eq!(blended.mode, RelationMode::Contextual);
    assert_eq!(blended.support, CONTEXT_SUPPORT);
    assert!(blended.values[1] > 0.0 && blended.values[2] > 0.0);
    assert!(blended.strength > 0.0 && blended.strength.is_finite());
}

#[test]
fn multi_unit_context_trace_does_not_inflate_unconditional_fallback() {
    let mut core = Core::new(GrownConfig::for_dimensions(6), 7);
    for axis in 0..6 {
        let mut dir = [0.0f32; 6];
        dir[axis] = 1.0;
        core.units.birth_of(&dir, 1, 0, (8, 0));
    }
    core.links
        .feed_forward
        .insert((NO_CONTEXT, 0), FeedRow::new(vec![(1, 0.7)], 5));
    let cue = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let ctx: Vec<[f32; 6]> = (2..6)
        .map(|axis| {
            let mut dir = [0.0f32; 6];
            dir[axis] = 1.0;
            dir
        })
        .collect();
    let refs: Vec<&[f32]> = ctx.iter().map(|v| v.as_slice()).collect();
    let plain = core.related_evidence(&cue, &[]).expect("plain");
    let with_ctx = core.related_evidence(&cue, &refs).expect("with_ctx");
    assert!((with_ctx.values[1] - plain.values[1]).abs() < 1e-6);
    assert!((with_ctx.strength - plain.strength).abs() < 1e-6);
}

#[test]
fn diffuse_shuffled_near_row_abstains_while_mature_near_cue_answers() {
    let mut core = Core::new(GrownConfig::for_dimensions(28), 7);
    for axis in 0..25 {
        let mut dir = [0.0f32; 28];
        dir[axis] = 1.0;
        core.units.birth_of(&dir, 20, 0, (32, 0));
    }
    // 24 diffuse targets summing to raw L1 = 1.20, each 0.05 < NEAR_FOCUSED_MIN.
    let diffuse: Vec<(u32, f32)> = (1..25).map(|u| (u, 0.05)).collect();
    core.links
        .feed_forward
        .insert((NO_CONTEXT, 0), FeedRow::new(diffuse, 24));
    let mut cue = [0.0f32; 28];
    cue[0] = 0.22;
    cue[27] = (1.0 - 0.22_f32 * 0.22_f32).sqrt();
    assert!(core.code_of(&cue).is_empty(), "not covered at 0.22");
    assert_eq!(
        core.related_evidence(&cue, &[]),
        None,
        "diffuse near row blocked"
    );
    // Clean focused partner row on the same mature unit (won = 20): answers!
    core.links
        .feed_forward
        .insert((NO_CONTEXT, 0), FeedRow::new(vec![(1, 0.65)], 6));
    let found = core.related_evidence(&cue, &[]).expect("mature near cue");
    assert_eq!(found.mode, RelationMode::Near);
    assert!((found.strength - 0.65).abs() < 1e-6);
    assert!((found.input_cosine - 0.22).abs() < 1e-5);
}

#[test]
fn self_cluster_near_spillover_below_half_mass_abstains() {
    let mut core = Core::new(GrownConfig::for_dimensions(4), 7);
    core.units.birth_of(&[1.0, 0.0, 0.0, 0.0], 1, 0, (8, 0));
    core.units.birth_of(&[0.0, 0.0, 1.0, 0.0], 1, 0, (8, 0));
    // Own unit 0 holds 0.80 of predicted mass, spillover unit 1 only 0.20 (share 0.20 < 0.50).
    core.links.feed_forward.insert(
        (NO_CONTEXT, 0),
        FeedRow::new(vec![(0, 0.80), (1, 0.20)], 10),
    );
    let cue = cue_at(0.3);
    assert_eq!(core.related_evidence(&cue, &[]), None);
}
