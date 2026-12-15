//! `internal.context.activate`: what follows the active memories, and when.
use super::*;
use crate::v2::StoreError;

const THIRD: f64 = 1.0 / 3.0;

#[tokio::test]
async fn a_transition_has_a_direction() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    arrive(&store, "s", &[3, 4], &[], t + 2 * SECOND).await;
    let late = t + 3600 * SECOND;
    assert_eq!(
        successors(&activate(&store, Some("s"), &[(1, 1.0)], late)),
        [2]
    );
    assert!(activate(&store, Some("s"), &[(2, 1.0)], late)
        .successors
        .is_empty());
    assert_eq!(successors(&activate(&store, None, &[(3, 1.0)], late)), [4]);
    assert!(activate(&store, None, &[(4, 1.0)], late)
        .successors
        .is_empty());
    let both = activate(&store, Some("s"), &[(1, 1.0), (2, 1.0)], late);
    assert_eq!(
        successors(&both),
        [2],
        "an active memory that followed an active one is a successor"
    );
    assert_eq!(
        both.transitions_examined, 1,
        "1 -> 2 counted once, not duplicated per session"
    );
    stop(&mut store);
}

#[tokio::test]
async fn what_followed_a_memory_like_the_query_is_a_successor_even_when_it_is_active() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "p", &[1], &[], t).await;
    arrive(&store, "p", &[2], &[1], t + SECOND).await;
    let late = t + 3600 * SECOND;
    let result = activate(&store, Some("q"), &[(1, 1.0), (2, 0.5)], late);
    assert_eq!(successors(&result), [2]);
    assert_eq!(result.successors[0].via.get(), 1);
    assert_eq!(result.successors[0].score, THIRD);
    stop(&mut store);
}

#[tokio::test]
async fn the_sessions_latest_turns_are_its_context_and_never_a_successor() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    let late = t + 3600 * SECOND;
    let own = activate(&store, Some("s"), &[(1, 1.0)], late);
    assert!(own.successors.is_empty(), "2 is s's latest turn");
    assert_eq!(own.transitions_examined, 1, "the pool entry is still read");
    for session in [Some("t"), Some("never")] {
        let other = activate(&store, session, &[(1, 1.0)], late);
        assert_eq!(successors(&other), [2], "{session:?} is not in s");
    }
    arrive(&store, "s", &[3, 4], &[2], t + 2 * SECOND).await;
    let walked = activate(&store, Some("s"), &[(3, 1.0)], late);
    assert!(
        walked.successors.is_empty(),
        "4 is s's latest turn and 3 an active memory leading to it"
    );
    stop(&mut store);
}

#[tokio::test]
async fn the_context_runs_back_while_a_transition_has_an_active_end() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "p", &[5], &[], t).await;
    arrive(&store, "p", &[2], &[5], t + SECOND).await;
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    arrive(&store, "s", &[7], &[2], t + 2 * SECOND).await;
    arrive(&store, "s", &[8], &[7], t + 3 * SECOND).await;
    let late = t + 3600 * SECOND;
    let past = activate(&store, Some("s"), &[(1, 1.0), (2, 1.0)], late);
    assert_eq!(
        successors(&past),
        [2, 7],
        "8 <- 7 has no active end: 1 -> 2 -> 7 is s's earlier past"
    );
    let chained = activate(&store, Some("s"), &[(5, 1.0), (7, 1.0)], late);
    assert!(
        chained.successors.is_empty(),
        "8 <- 7 <- 2: the context reaches 2 through the active 7, so p's 5 -> 2 is dropped"
    );
    assert_eq!(
        successors(&activate(&store, Some("s"), &[(5, 1.0)], late)),
        [2],
        "with 7 not active the walk stops at 8, and 2 is a successor"
    );
    let reached = activate(&store, Some("s"), &[(1, 1.0), (7, 1.0)], late);
    assert!(
        reached.successors.is_empty(),
        "with 1 active as well, the context reaches s's first turn"
    );
    assert_eq!(
        successors(&activate(&store, None, &[(1, 1.0), (7, 1.0)], late)),
        [2, 8],
        "a session without rows has no context"
    );
    stop(&mut store);
}

#[tokio::test]
async fn the_pool_answers_for_a_session_that_never_saw_the_pair() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    arrive(&store, "t", &[5], &[], t).await;
    let late = t + 3600 * SECOND;
    for session in [Some("t"), Some("never")] {
        let result = activate(&store, session, &[(1, 1.0)], late);
        assert_eq!(successors(&result), [2], "{session:?}");
        let successor = &result.successors[0];
        assert_eq!((successor.via.get(), successor.evidence_count), (1, 1));
        assert_eq!(successor.score, THIRD);
        assert!(!successor.due);
    }
    stop(&mut store);
}

#[tokio::test]
async fn a_session_label_alone_cannot_override_stronger_pool_evidence() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 20).await;
    let t = epoch();
    arrive(&store, "s", &[10], &[], t).await;
    arrive(&store, "s", &[11], &[10], t + SECOND).await;
    for name in ["p", "q", "r"] {
        arrive(&store, name, &[10], &[], t).await;
        arrive(&store, name, &[12], &[10], t + SECOND).await;
    }
    // Later turns of their own, so that 10 -> 11 and 10 -> 12 are past the
    // context of s and of p.
    arrive(&store, "s", &[40, 41], &[11], t + 2 * SECOND).await;
    arrive(&store, "p", &[42, 43], &[12], t + 2 * SECOND).await;
    let late = t + 3600 * SECOND;
    let own = activate(&store, Some("s"), &[(10, 1.0)], late);
    assert_eq!(successors(&own), [12, 11]);
    assert_eq!(
        own.successors[0].score,
        0.75 * 0.6,
        "pool evidence outranks one observation in the current session"
    );
    assert_eq!(
        own.successors[1].score,
        0.25 * THIRD,
        "one of four observations"
    );
    assert_eq!(own.transitions_examined, 2);
    let pool = activate(&store, None, &[(10, 1.0)], late);
    assert_eq!(
        successors(&pool),
        [12, 11],
        "the pool alone ranks by its own counts"
    );
    assert_eq!(pool.successors[1].score, 0.25 * THIRD);
    let other = activate(&store, Some("p"), &[(10, 1.0)], late);
    assert_eq!(successors(&other), [12, 11]);
    assert_eq!(
        other.successors[0].score,
        0.75 * 0.6,
        "the same pool evidence"
    );
    let first = store
        .activate("a", &query(Some("s"), &[(10, 1.0)], late, 1), deadline())
        .unwrap();
    assert_eq!(successors(&first), [12]);
    stop(&mut store);
}

#[tokio::test]
async fn intervals_set_when_a_successor_is_due() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 20).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + 10 * SECOND).await;
    arrive(&store, "timing", &[1], &[], t).await;
    let at = |now: u64| activate(&store, Some("timing"), &[(1, 1.0)], now).successors[0].clone();
    let on_time = at(t + 10 * SECOND);
    assert!(on_time.due);
    assert_eq!(on_time.score, 2.0 * THIRD, "timing 1 + exp(0)");
    let near = at(t + 10 * SECOND + SECOND / 2);
    assert!(near.due);
    assert_eq!(near.score, THIRD * (1.0 + (-0.125_f64).exp()));
    assert!(!at(t + 12 * SECOND).due, "two deviations of 1 s late");
    assert!(!at(t + 8 * SECOND).due, "two deviations early");
    assert_eq!(at(t + 100 * SECOND).score, THIRD);
    arrive(&store, "s", &[3, 4], &[], t + 20 * SECOND).await;
    arrive(&store, "timing", &[3], &[], t + 20 * SECOND).await;
    let together = activate(&store, Some("timing"), &[(3, 1.0)], t + 20 * SECOND);
    assert!(
        together.successors[0].due,
        "interval 0 inside one experience"
    );
    assert!(!activate(&store, Some("timing"), &[(3, 1.0)], t + 21 * SECOND).successors[0].due);
    stop(&mut store);
}

#[tokio::test]
async fn repeated_transitions_use_the_mean_and_spread_of_their_intervals() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 20).await;
    let (u, v) = (epoch(), epoch() + 600 * SECOND);
    arrive(&store, "s", &[5], &[], u).await;
    arrive(&store, "s", &[6], &[5], u + 10 * SECOND).await;
    arrive(&store, "s", &[5], &[], v).await;
    arrive(&store, "s", &[6], &[5], v + 20 * SECOND).await;
    {
        let state = store.state.read();
        let (_, stats) = state.pools["a"].graph.pool().targets(id(5)).next().unwrap();
        assert_eq!((stats.n, stats.timed), (2, 2));
        assert_eq!(stats.sum_interval_us, 30 * SECOND as u128);
    }
    arrive(&store, "timing", &[5], &[], v).await;
    let mean = activate(&store, Some("timing"), &[(5, 1.0)], v + 15 * SECOND).successors[0].clone();
    assert!(
        mean.due,
        "elapsed since 5's latest time equals the 15 s mean"
    );
    assert_eq!(mean.evidence_count, 2);
    assert_eq!(
        mean.score,
        1.0 * 0.5 * 2.0,
        "p 1, confidence 2 / 4, timing 2"
    );
    let late = activate(&store, Some("timing"), &[(5, 1.0)], v + 21 * SECOND).successors[0].clone();
    assert!(!late.due, "6 s past the mean is 1.2 deviations of 5 s");
    stop(&mut store);
}

#[tokio::test]
async fn weights_scale_scores_and_via_names_the_largest_contribution() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 20).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[9], &[1], t + SECOND).await;
    arrive(&store, "s", &[3], &[], t).await;
    arrive(&store, "s", &[9], &[3], t + SECOND).await;
    let late = t + 3600 * SECOND;
    let result = activate(&store, None, &[(1, 0.25), (3, 0.5)], late);
    let successor = &result.successors[0];
    assert_eq!(successor.memory_id.get(), 9);
    assert_eq!(successor.via.get(), 3);
    assert_eq!(successor.evidence_count, 2);
    assert_eq!(successor.score, 0.25 * THIRD + 0.5 * THIRD);
    let tie = activate(&store, None, &[(1, 1.0), (3, 1.0)], late);
    assert_eq!(
        tie.successors[0].via.get(),
        1,
        "a tie keeps the lower memory ID"
    );
    stop(&mut store);
}

#[tokio::test]
async fn a_bad_payload_or_missing_pool_refuses_and_an_empty_pool_answers_nothing() {
    let root = directory();
    let mut store = open(root.path());
    let now = epoch();
    let read = |q: &ContextActivate| store.activate("a", q, deadline());
    assert!(matches!(
        read(&query(None, &[(1, 1.0)], now, 4)),
        Err(StoreError::PoolNotFound)
    ));
    create(&store, "a", 10).await;
    let many: Vec<(u64, f64)> = (1..=65).map(|value| (value, 1.0)).collect();
    let one: &[(u64, f64)] = &[(2, 1.0)];
    let bad_ctx = |ctx: &[&[(u64, f64)]]| query_with_context(None, &[(1, 1.0)], ctx, now, 4);
    for refused in [
        query(None, &[], now, 4),
        query(None, &many, now, 4),
        query(None, &[(1, 1.0), (1, 0.5)], now, 4),
        query(None, &[(1, 0.0)], now, 4),
        query(None, &[(1, 1.5)], now, 4),
        query(None, &[(1, 1.0)], now, 0),
        query(None, &[(1, 1.0)], now, 65),
        bad_ctx(&[one, one, one, one]),
        bad_ctx(&[many.as_slice()]),
        bad_ctx(&[&[(2, 1.0), (2, 0.5)][..]]),
        bad_ctx(&[&[(2, 0.0)][..]]),
        bad_ctx(&[&[(2, f64::NAN)][..]]),
        bad_ctx(&[&[(2, f64::INFINITY)][..]]),
    ] {
        assert!(matches!(read(&refused), Err(StoreError::Contract(_))));
    }
    let empty = read(&query(Some("s"), &[(1, 1.0)], now, 4)).unwrap();
    assert!(empty.successors.is_empty());
    assert_eq!(empty.transitions_examined, 0);
    assert_eq!(empty.backoff.as_deref(), Some("no_context"));
    let empty_pos = read(&bad_ctx(&[&[][..]])).unwrap();
    assert_eq!(empty_pos.backoff.as_deref(), Some("insufficient_support"));
    stop(&mut store);
}
