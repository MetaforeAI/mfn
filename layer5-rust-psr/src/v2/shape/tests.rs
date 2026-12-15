use super::*;
use std::time::{Duration, Instant};

const BUDGET: usize = 4 * 1024 * 1024;

fn edge(from: u16, to: u16, kind: EdgeKind) -> Edge {
    Edge { from, to, kind }
}

fn observe(table: &mut Table, node_count: u16, edges: Vec<Edge>, extends: u16, at: u64) {
    let request = ObserveRequest {
        occurred_at_us: at,
        node_count,
        edges,
        extends,
    };
    let graph = request.graph().unwrap();
    let (victims, dropped) = plan(table, &graph, extends, BUDGET).unwrap();
    let prepared = table
        .prepare(increments(&graph, extends), victims, dropped, BUDGET)
        .unwrap();
    table.apply(prepared, at);
}

fn complete_of(
    table: &Table,
    context_count: u16,
    candidate_count: u16,
    edges: Vec<Edge>,
    top_k: usize,
) -> Vec<Completion> {
    let request = CompleteRequest {
        context_count,
        candidate_count,
        edges,
        top_k,
    };
    let graph = request.graph().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    complete(
        table,
        &graph,
        context_count,
        candidate_count,
        top_k,
        deadline,
    )
    .unwrap()
}

fn square_edges() -> Vec<Edge> {
    vec![
        edge(0, 1, EdgeKind::Then),
        edge(1, 2, EdgeKind::Then),
        edge(2, 3, EdgeKind::Then),
        edge(0, 3, EdgeKind::Together),
    ]
}

fn zigzag_edges() -> Vec<Edge> {
    vec![
        edge(0, 1, EdgeKind::Then),
        edge(1, 2, EdgeKind::Then),
        edge(2, 3, EdgeKind::Then),
    ]
}

fn square_and_zigzag_candidates() -> Vec<Edge> {
    vec![
        edge(0, 1, EdgeKind::Then),
        edge(1, 2, EdgeKind::Then),
        // candidate 0 (vertex 3): square closure
        edge(2, 3, EdgeKind::Then),
        edge(0, 3, EdgeKind::Together),
        // candidate 1 (vertex 4): open zig-zag chain
        edge(2, 4, EdgeKind::Then),
    ]
}

#[test]
fn square_seen_six_times_strictly_beats_zigzag_seen_twice() {
    let mut table = Table::default();
    for at in 0..6 {
        observe(&mut table, 4, square_edges(), 1, 100 + at);
    }
    for at in 6..8 {
        observe(&mut table, 4, zigzag_edges(), 1, 100 + at);
    }
    let answer = complete_of(&table, 3, 2, square_and_zigzag_candidates(), 4);
    assert_eq!(answer.len(), 2, "{answer:?}");
    assert_eq!(
        (
            answer[0].candidate,
            answer[0].kind.as_str(),
            answer[0].support
        ),
        (0, "square", 6)
    );
    assert_eq!(
        (
            answer[1].candidate,
            answer[1].kind.as_str(),
            answer[1].support
        ),
        (1, "chain", 2)
    );
    assert!(answer[0].score > answer[1].score, "{answer:?}");
    let top_one = complete_of(&table, 3, 2, square_and_zigzag_candidates(), 1);
    assert_eq!(top_one.len(), 1);
    assert_eq!(top_one[0].candidate, 0);
}

#[test]
fn common_zigzag_beats_rare_square_when_frequencies_flip() {
    let mut table = Table::default();
    for at in 0..2 {
        observe(&mut table, 4, square_edges(), 1, at);
    }
    for at in 2..8 {
        observe(&mut table, 4, zigzag_edges(), 1, at);
    }
    let answer = complete_of(&table, 3, 2, square_and_zigzag_candidates(), 4);
    assert_eq!(answer.len(), 2, "{answer:?}");
    assert_eq!(
        (
            answer[0].candidate,
            answer[0].kind.as_str(),
            answer[0].support
        ),
        (1, "chain", 6)
    );
    assert_eq!(
        (
            answer[1].candidate,
            answer[1].kind.as_str(),
            answer[1].support
        ),
        (0, "square", 2)
    );
    assert!(answer[0].score > answer[1].score, "{answer:?}");
}

#[test]
fn triangle_completes_at_natural_size_and_inside_longer_context() {
    let mut table = Table::default();
    let tri = vec![
        edge(0, 1, EdgeKind::Then),
        edge(1, 2, EdgeKind::Then),
        edge(2, 0, EdgeKind::Together), // reversed together normalizes to (0, 2)
    ];
    for at in 0..4 {
        observe(&mut table, 3, tri.clone(), 1, 10 + at);
    }
    let answer = complete_of(&table, 2, 1, tri, 4);
    assert_eq!(answer.len(), 1, "{answer:?}");
    assert_eq!(
        (
            answer[0].candidate,
            answer[0].kind.as_str(),
            answer[0].support
        ),
        (0, "triangle", 4)
    );
    // Longer 4-node context ending in a triangle on (2, 3, c0):
    let longer = vec![
        edge(0, 1, EdgeKind::Then),
        edge(1, 2, EdgeKind::Then),
        edge(2, 3, EdgeKind::Then),
        edge(3, 4, EdgeKind::Then),
        edge(2, 4, EdgeKind::Together),
    ];
    let matched = complete_of(&table, 4, 1, longer, 4);
    assert_eq!(matched.len(), 1, "{matched:?}");
    assert_eq!(
        (
            matched[0].candidate,
            matched[0].kind.as_str(),
            matched[0].support
        ),
        (0, "triangle", 4)
    );
}

#[test]
fn unseen_and_shuffled_topologies_abstain_cleanly() {
    let mut table = Table::default();
    // Single observation below MIN_SUPPORT (2) abstains.
    observe(&mut table, 4, square_edges(), 1, 1);
    assert!(complete_of(&table, 3, 2, square_and_zigzag_candidates(), 4).is_empty());
    // Train only squares (support 6), never open chains or shuffled graphs.
    for at in 2..7 {
        observe(&mut table, 4, square_edges(), 1, at);
    }
    // Open zig-zag candidate alone must abstain (not learned).
    let open_only = vec![
        edge(0, 1, EdgeKind::Then),
        edge(1, 2, EdgeKind::Then),
        edge(2, 3, EdgeKind::Then),
    ];
    assert!(complete_of(&table, 3, 1, open_only, 4).is_empty());
    // Shuffled edge kinds / directions must abstain.
    let shuffled = vec![
        edge(0, 1, EdgeKind::Together),
        edge(1, 2, EdgeKind::Together),
        edge(3, 2, EdgeKind::Then),
        edge(0, 3, EdgeKind::Together),
    ];
    assert!(complete_of(&table, 3, 1, shuffled, 4).is_empty());
    // Disconnected candidate abstains.
    let disconnected = vec![edge(0, 1, EdgeKind::Then), edge(1, 2, EdgeKind::Then)];
    assert!(complete_of(&table, 3, 1, disconnected.clone(), 4).is_empty());
    assert!(complete_of(&table, 3, 0, disconnected, 4).is_empty());
}

#[test]
fn closure_branch_all_together_triangle_and_multi_extends_classify_accurately() {
    let mut table = Table::default();
    // Multi-extension: context 0..3 with candidate 3 (closure) and candidate 4 (branch).
    let multi = vec![
        edge(0, 1, EdgeKind::Together),
        edge(1, 2, EdgeKind::Together),
        edge(0, 3, EdgeKind::Together),
        edge(2, 3, EdgeKind::Together),
        edge(1, 4, EdgeKind::Together),
    ];
    for at in 0..3 {
        observe(&mut table, 5, multi.clone(), 2, at);
    }
    let answer = complete_of(&table, 3, 2, multi, 4);
    assert_eq!(answer.len(), 2, "{answer:?}");
    assert_eq!(
        (answer[0].candidate, answer[0].kind.as_str()),
        (0, "closure")
    );
    assert_eq!(
        (answer[1].candidate, answer[1].kind.as_str()),
        (1, "branch")
    );
    // All-together triangle (k = 2).
    let tri = vec![
        edge(0, 1, EdgeKind::Together),
        edge(0, 2, EdgeKind::Together),
        edge(1, 2, EdgeKind::Together),
    ];
    for at in 10..13 {
        observe(&mut table, 3, tri.clone(), 1, at);
    }
    let tri_out = complete_of(&table, 2, 1, tri, 4);
    assert_eq!(tri_out.len(), 1);
    assert_eq!(tri_out[0].kind, "triangle");
}

#[test]
fn canonical_keys_and_budget_bounds_hold() {
    let ctx = ContextSig::checked(3, 0x041).unwrap();
    let att = AttachSig::checked(0x044, 3).unwrap();
    let key = ShapeKey {
        context: ctx,
        attach: att,
    };
    let bytes = key.key();
    assert_eq!(bytes.len(), SHAPE_KEY_BYTES);
    let (decoded, rest) = ShapeKey::read_key(&bytes).unwrap();
    assert_eq!(decoded, key);
    assert!(rest.is_empty());
    assert!(ContextSig::checked(0, 0).is_err());
    assert!(ContextSig::checked(5, 0).is_err());
    assert!(ContextSig::checked(1, 1).is_err());
    assert!(AttachSig::checked(0, 2).is_err());
    assert!(AttachSig::checked(1 << 6, 2).is_err());
    assert_eq!(MAX_OBSERVE_SHAPES, 32);
    assert_eq!(crate::v2::MIN_POOL_BUDGET, 2 * MAX_OBSERVE_BYTES);
    assert_eq!(crate::v2::DEFAULT_POOL_BUDGET, 4 * 1024 * 1024);
}

fn diamond_observe_edges() -> Vec<Edge> {
    vec![
        edge(0, 1, EdgeKind::Then),
        edge(0, 2, EdgeKind::Then),
        edge(1, 3, EdgeKind::Then),
        edge(0, 1, EdgeKind::Together),
        edge(0, 2, EdgeKind::Together),
        edge(1, 3, EdgeKind::Together),
        edge(2, 3, EdgeKind::Together),
    ]
}

fn diamond_fork_context() -> Vec<Edge> {
    vec![
        edge(0, 1, EdgeKind::Then),
        edge(0, 2, EdgeKind::Then),
        edge(0, 1, EdgeKind::Together),
        edge(0, 2, EdgeKind::Together),
    ]
}

#[test]
fn attach_sig_helpers_distinguish_then_directions_and_together_counts() {
    let pure_closure = AttachSig::checked((1 << 5) | (1 << 8), 3).unwrap();
    assert!(!pure_closure.has_any_then(3));
    assert!(!pure_closure.has_any_then_from(3));
    assert_eq!(pure_closure.together_count(3), 2);
    let with_then_from = AttachSig::checked((1 << 3) | (1 << 5) | (1 << 8), 3).unwrap();
    assert!(with_then_from.has_any_then(3));
    assert!(with_then_from.has_any_then_from(3));
    assert_eq!(with_then_from.together_count(3), 2);
    let reverse_then = AttachSig::checked((1 << 4) | (1 << 5) | (1 << 8), 3).unwrap();
    assert!(reverse_then.has_any_then(3));
    assert!(!reverse_then.has_any_then_from(3));
    assert_eq!(reverse_then.together_count(3), 2);
}

#[test]
fn pre_completion_diamond_matches_closure_and_rejects_decoy_and_noise() {
    let mut table = Table::default();
    let mut query = diamond_fork_context();
    query.extend([
        edge(1, 3, EdgeKind::Together),
        edge(2, 3, EdgeKind::Together),
        edge(1, 4, EdgeKind::Together),
    ]);
    // Single observation below MIN_SUPPORT (2) abstains.
    observe(&mut table, 4, diamond_observe_edges(), 1, 10);
    assert!(complete_of(&table, 3, 2, query.clone(), 4).is_empty());
    // Four learned diamond closures match pre-completion q-join and reject q-decoy.
    for at in 11..14 {
        observe(&mut table, 4, diamond_observe_edges(), 1, at);
    }
    let answer = complete_of(&table, 3, 2, query, 4);
    assert_eq!(answer.len(), 1, "{answer:?}");
    assert_eq!(
        (
            answer[0].candidate,
            answer[0].kind.as_str(),
            answer[0].support
        ),
        (0, "closure", 4)
    );
    // Rewired noise (single together edge) abstains.
    let mut rewired = diamond_fork_context();
    rewired.push(edge(1, 3, EdgeKind::Together));
    assert!(complete_of(&table, 3, 1, rewired, 4).is_empty());
    // Open then-only edge (has_any_then == true, together_count == 0) abstains.
    let mut open_only = diamond_fork_context();
    open_only.push(edge(2, 3, EdgeKind::Then));
    assert!(complete_of(&table, 3, 1, open_only, 4).is_empty());
    // Reverse then(cand -> ctx) is not a pure closure and abstains.
    let mut reversed = diamond_fork_context();
    reversed.extend([
        edge(3, 1, EdgeKind::Then),
        edge(1, 3, EdgeKind::Together),
        edge(2, 3, EdgeKind::Together),
    ]);
    assert!(complete_of(&table, 3, 1, reversed, 4).is_empty());
}

#[test]
fn cold_k1_observations_never_trigger_pre_completion_fallback() {
    let mut table = Table::default();
    let pair = vec![edge(0, 1, EdgeKind::Then), edge(0, 1, EdgeKind::Together)];
    for at in 0..5 {
        observe(&mut table, 2, pair.clone(), 1, at);
    }
    let mut query = diamond_fork_context();
    query.extend([
        edge(1, 3, EdgeKind::Together),
        edge(2, 3, EdgeKind::Together),
    ]);
    assert!(complete_of(&table, 3, 1, query, 4).is_empty());
}

#[test]
fn low_support_exact_observation_does_not_shadow_pre_completion_closure() {
    let mut table = Table::default();
    for at in 0..4 {
        observe(&mut table, 4, diamond_observe_edges(), 1, at);
    }
    // One pure-closure observation (support == 1 < MIN_SUPPORT) must not shadow support-4 closure.
    let mut pure_once = diamond_fork_context();
    pure_once.extend([
        edge(1, 3, EdgeKind::Together),
        edge(2, 3, EdgeKind::Together),
    ]);
    observe(&mut table, 4, pure_once.clone(), 1, 99);
    let answer = complete_of(&table, 3, 1, pure_once, 4);
    assert_eq!(answer.len(), 1, "{answer:?}");
    assert_eq!(
        (
            answer[0].candidate,
            answer[0].kind.as_str(),
            answer[0].support
        ),
        (0, "closure", 4)
    );
}

#[test]
fn pre_completion_requires_stored_leaf_together_bits_and_rejects_root_arm_decoy() {
    let mut table = Table::default();
    // Learned diamond also carries together(0, 3) alongside leaves (1, 3) and (2, 3).
    let mut learned = diamond_observe_edges();
    learned.push(edge(0, 3, EdgeKind::Together));
    for at in 0..4 {
        observe(&mut table, 4, learned.clone(), 1, at);
    }
    // Candidate 0 closes leaves {1, 2}; candidate 1 decoy attaches only to root+arm {0, 1}.
    let mut query = diamond_fork_context();
    query.extend([
        edge(1, 3, EdgeKind::Together),
        edge(2, 3, EdgeKind::Together),
        edge(0, 4, EdgeKind::Together),
        edge(1, 4, EdgeKind::Together),
    ]);
    let answer = complete_of(&table, 3, 2, query, 4);
    assert_eq!(answer.len(), 1, "{answer:?}");
    assert_eq!(
        (
            answer[0].candidate,
            answer[0].kind.as_str(),
            answer[0].support
        ),
        (0, "closure", 4)
    );
}
