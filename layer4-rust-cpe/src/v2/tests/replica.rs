//! What the layer answers, taken whole so that a live store, a store opened from a
//! copy of its files and one opened after a checkpoint can be compared exactly.
use super::*;
use crate::v2::ContextPath;

/// A small deterministic generator: the same seed gives the same history.
pub(super) struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    pub fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
    /// `count` distinct memory values in 1..=9, none of them in `avoid`.
    pub fn pick(&mut self, count: usize, avoid: &[u64]) -> Vec<u64> {
        let mut out: Vec<u64> = Vec::new();
        while out.len() < count {
            let value = 1 + self.below(9);
            if !out.contains(&value) && !avoid.contains(&value) {
                out.push(value);
            }
        }
        out
    }
}

/// Stats, the path of every memory 1..=9 and its activation pool-wide and in three
/// sessions.
pub(super) fn view(store: &CpeStore, now: u64) -> String {
    let stats = store.stats();
    let mut out = format!(
        "rows {} memories {} transitions {} sessions {} bytes {}\n",
        stats.rows, stats.memories, stats.transitions, stats.sessions, stats.charged_bytes
    );
    for value in 1..=9u64 {
        let query = ContextPath {
            memory_id: id(value),
            max_nodes: 8,
        };
        let path = store.path("a", &query, deadline()).unwrap();
        out += &format!("path {value}: {path:?}\n");
        for name in [None, Some("s0"), Some("s1"), Some("s2")] {
            let act = activate(store, name, &[(value, 1.0)], now);
            out += &format!("act {value} {name:?}: {act:?}\n");
        }
    }
    out
}

/// A copy of a store's directory: the files as a SIGKILL after the last
/// acknowledged flush would leave them.
pub(super) fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir(to).unwrap();
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o700)).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// The view of a store opened from a copy of `store`'s files, which must be healthy.
pub(super) fn view_of_copy(root: &std::path::Path, now: u64) -> String {
    let image = directory();
    let copy = image.path().join("copy");
    copy_dir(root, &copy);
    let mut opened = open(&copy);
    assert!(opened.healthy(), "a store opened from the files is healthy");
    assert_consistent(&opened);
    let seen = view(&opened, now);
    stop(&mut opened);
    seen
}

/// After a flush, the live view equals the view from a copy of the files, and the
/// view after a checkpoint and a copy of those files.
pub(super) async fn assert_replays(
    store: &CpeStore,
    root: &std::path::Path,
    now: u64,
    about: &str,
) {
    let flushed = store.flush(Duration::from_secs(5)).await;
    assert!(flushed.is_ok(), "{about}: flush failed: {flushed:?}");
    assert!(store.healthy(), "{about}: the live layer is healthy");
    assert_consistent(store);
    let live = view(store, now);
    assert_eq!(view_of_copy(root, now), live, "{about}: replay differs");
    store.checkpoint().unwrap();
    assert_eq!(view(store, now), live, "{about}: a checkpoint changed live");
    assert_eq!(view_of_copy(root, now), live, "{about}: checkpoint differs");
}
