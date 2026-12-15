//! The session's context in `internal.context.activate`: where the walk back from the
//! session's latest turn goes, where it stops, and what it never answers.
use super::*;

#[tokio::test]
async fn the_context_walk_is_bounded_whatever_the_session_holds() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 400).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    for n in 0..40u64 {
        arrive(&store, "s", &[10 + n], &[1], t + (2 * n + 1) * SECOND).await;
        arrive(&store, "s", &[1], &[10 + n], t + (2 * n + 2) * SECOND).await;
    }
    let late = t + 3600 * SECOND;
    let read = activate(&store, Some("s"), &[(1, 1.0)], late);
    let found = successors(&read);
    assert!(
        found.contains(&11),
        "11 is 70 turns back in s, not its context"
    );
    for recent in [46, 47, 48, 49] {
        assert!(
            !found.contains(&recent),
            "{recent} is within s's last 8 turns"
        );
    }
    assert!(found.contains(&45), "45 is past the bound of 8 turns");
    stop(&mut store);
}

#[tokio::test]
async fn a_memory_twice_in_a_session_is_walked_at_its_latest_earlier_row() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    for (step, (memory, previous)) in [
        (7, None),
        (1, Some(7)),
        (2, Some(1)),
        (8, Some(2)),
        (1, Some(8)),
    ]
    .into_iter()
    .enumerate()
    {
        let previous: Vec<u64> = previous.into_iter().collect();
        arrive(&store, "s", &[memory], &previous, t + step as u64 * SECOND).await;
    }
    let late = t + 3600 * SECOND;
    assert_eq!(
        successors(&activate(&store, Some("s"), &[(1, 1.0)], late)),
        [2],
        "the latest 1 and 8 before it are the context; 2 followed the earlier 1"
    );
    let through = activate(&store, Some("s"), &[(1, 1.0), (8, 1.0)], late);
    assert!(
        through.successors.is_empty(),
        "8 active: the walk goes on to 2, the earlier 1 and 7"
    );
    stop(&mut store);
}

#[tokio::test]
async fn the_walk_ends_where_the_earlier_memory_has_no_earlier_row_in_the_session() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "t", &[9], &[], t).await;
    arrive(&store, "t", &[4], &[9], t + SECOND).await;
    arrive(&store, "s", &[3], &[9], t + 2 * SECOND).await;
    let late = t + 3600 * SECOND;
    assert_eq!(
        successors(&activate(&store, Some("s"), &[(9, 1.0)], late)),
        [4],
        "s's context is 3 and 9, which has no row in s"
    );
    assert_eq!(
        successors(&activate(&store, Some("t"), &[(9, 1.0)], late)),
        [3],
        "t's context is 4 and its 9"
    );
    stop(&mut store);
}

#[tokio::test]
async fn one_memory_in_two_sessions_is_one_sessions_context_and_the_others_successor() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[9], &[1], t + SECOND).await;
    arrive(&store, "t", &[1], &[], t).await;
    arrive(&store, "t", &[9], &[1], t + SECOND).await;
    arrive(&store, "t", &[5], &[9], t + 2 * SECOND).await;
    let late = t + 3600 * SECOND;
    let own = activate(&store, Some("s"), &[(1, 1.0)], late);
    assert!(
        own.successors.is_empty(),
        "9 is s's latest turn: t's transition into it is dropped too"
    );
    let other = activate(&store, Some("t"), &[(1, 1.0)], late);
    assert_eq!(successors(&other), [9], "for t, 9 is past its context");
    stop(&mut store);
}

#[tokio::test]
async fn the_sessions_latest_turn_is_kept_across_a_forget_and_a_restart() {
    let root = directory();
    let mut store = open(root.path());
    create(&store, "a", 10).await;
    let t = epoch();
    arrive(&store, "s", &[1], &[], t).await;
    arrive(&store, "s", &[2], &[1], t + SECOND).await;
    arrive(&store, "s", &[3], &[2], t + 2 * SECOND).await;
    let late = t + 3600 * SECOND;
    let read = |store: &CpeStore| successors(&activate(store, Some("s"), &[(1, 1.0)], late));
    assert_eq!(read(&store), [2], "3 is s's latest turn, 2 is past it");
    forget(&store, 3).await;
    assert!(read(&store).is_empty(), "with 3 gone, 2 is s's latest turn");
    stop(&mut store);
    store = open(root.path());
    assert!(read(&store).is_empty(), "the same after a restart");
    store.checkpoint().unwrap();
    stop(&mut store);
    store = open(root.path());
    assert!(read(&store).is_empty(), "and from the checkpoint");
    stop(&mut store);
}
