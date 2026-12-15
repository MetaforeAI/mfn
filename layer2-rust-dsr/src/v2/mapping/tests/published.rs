//! What layer 2 publishes against what it was taught, after every learn of
//! the second review's traffic (`taught`): no published direction, and no
//! published centre, is within cosine `CLOSE` of an input unless at least
//! `PUBLISH_AFTER` inputs lie within `CLOSE_SPREAD` of that closeness, with
//! inputs told apart by their bits and, again, with near copies (cosine
//! `SAME_INPUT` or closer) merged; a memory that keeps arriving neither
//! stops publication nor comes to dominate what is published; and every
//! read and row is the published state (what a restart gives).
use super::taught::{
    again, clusters, copies, far, keeps_arriving, near, near_three, unit, uses, Taught,
};
use super::{bits, grown, member, sparse, vector};
use crate::v2::mapping::grown::Grown;
use crate::v2::mapping::provisional::PUBLISH_AFTER;
use crate::v2::mapping::recent::{CLOSE, CLOSE_SPREAD, RECENT_INPUTS, SAME_INPUT};
use crate::v2::mapping::rows::{from_rows, RowState};
use crate::v2::mapping::sparse::Sparse;
use crate::v2::mapping::{Codes, Mapping, Stream};

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let length = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    let product = length(a) * length(b);
    if product == 0.0 {
        0.0
    } else {
        dot / product
    }
}

/// The inputs taught, once per bit pattern, and grouped into near copies.
struct Inputs<'a> {
    distinct: Vec<&'a [f32]>,
    groups: Vec<Vec<usize>>,
}

impl<'a> Inputs<'a> {
    fn of(seen: &[&'a [f32]]) -> Self {
        let mut distinct: Vec<&[f32]> = Vec::new();
        for &input in seen {
            if !distinct.iter().any(|d| bits(d) == bits(input)) {
                distinct.push(input);
            }
        }
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for (at, input) in distinct.iter().enumerate() {
            let copy = |group: &&mut Vec<usize>| cosine(distinct[group[0]], input) >= SAME_INPUT;
            match groups.iter_mut().find(copy) {
                Some(group) => group.push(at),
                None => groups.push(vec![at]),
            }
        }
        assert!(distinct.len() <= RECENT_INPUTS, "every input is recent");
        Self { distinct, groups }
    }

    /// The contract's sentence: `None` when `direction` keeps it, else its
    /// closeness to the nearest input; `merged` counts near copies once.
    fn breach(&self, direction: &[f32], merged: bool) -> Option<f32> {
        let each: Vec<f32> = self.distinct.iter().map(|x| cosine(direction, x)).collect();
        let nearest = each.iter().copied().fold(f32::MIN, f32::max);
        let close = |c: f32| c >= nearest - CLOSE_SPREAD;
        let company = if merged {
            let best = |group: &Vec<usize>| group.iter().map(|&i| each[i]).fold(f32::MIN, f32::max);
            self.groups
                .iter()
                .filter(|group| close(best(group)))
                .count()
        } else {
            each.iter().filter(|&&c| close(c)).count()
        };
        (nearest > CLOSE && company < PUBLISH_AFTER).then_some(nearest)
    }

    /// Every way `direction` breaks the sentence, described.
    fn breaches(&self, direction: &[f32], what: &str) -> Vec<String> {
        let found = [(false, "by bits"), (true, "copies merged")].into_iter();
        let broken =
            found.filter_map(|(merged, how)| self.breach(direction, merged).map(|c| (c, how)));
        broken
            .map(|(c, how)| format!("{what} at {c:.4} ({how})"))
            .collect()
    }
}

fn directions<M: Codes>(mapping: &M) -> Vec<(u32, Vec<f32>)> {
    (0..512u32)
        .filter_map(|unit| mapping.direction(unit).map(|d| (unit, d)))
        .collect()
}

/// A mapping and its published centre's mean.
pub(super) trait Centred: Mapping + Codes + RowState {
    fn mean(&self) -> &[f32];
}

impl Centred for Grown {
    fn mean(&self) -> &[f32] {
        self.published_mean()
    }
}

impl Centred for Sparse {
    fn mean(&self) -> &[f32] {
        self.published_mean()
    }
}

/// After every learn of `taught`: every published direction and the
/// published centre against the inputs taught so far.
fn checked<M: Centred>(make: impl Fn() -> M, taught: &Taught, case: &str) -> Vec<String> {
    let (mut mapping, mut found) = (make(), Vec::new());
    for at in 0..taught.learns.len() {
        taught.teach(&mut mapping, at);
        let seen = taught.seen(at);
        let inputs = Inputs::of(&seen);
        for (unit, direction) in directions(&mapping) {
            found.extend(inputs.breaches(&direction, &format!("{case} learn {at} unit {unit}")));
        }
        found.extend(inputs.breaches(mapping.mean(), &format!("{case} learn {at} centre")));
    }
    found
}

type Case = (&'static str, fn(u64) -> Taught);

const CASES: [Case; 9] = [
    ("far", far),
    ("clusters noise 0.3", |seed| clusters(seed, 0.3)),
    ("clusters noise 0.8", |seed| clusters(seed, 0.8)),
    ("three near + 6", |seed| near_three(seed, 6)),
    ("three near + 1", |seed| near_three(seed, 1)),
    ("founder + 4 copies (0.7)", |seed| copies(seed, 0.7)),
    ("founder + 4 copies (0.95)", |seed| copies(seed, 0.95)),
    ("use events", uses),
    ("one memory again and again", again),
];

#[test]
fn nothing_published_is_near_one_input_unless_inputs_keep_it_company() {
    let mut found = Vec::new();
    for (case, make) in CASES {
        for seed in 100..140u64 {
            let taught = make(seed);
            let name = format!("{case} seed {seed}");
            found.extend(checked(grown, &taught, &format!("grown {name}")));
            found.extend(checked(sparse, &taught, &format!("sparse {name}")));
        }
    }
    assert!(
        found.is_empty(),
        "{} breaches: {:?}",
        found.len(),
        &found[..found.len().min(12)]
    );
}

/// How often the centre is published in 150 arrivals with one memory
/// coming back every `every`-th time, how many directions are published at
/// the end, and the nearest anything published came to that memory.
fn starved<M: Centred>(make: impl Fn() -> M, every: usize) -> (usize, usize, f32) {
    let taught = keeps_arriving(every);
    let repeated = taught.vectors[0].clone();
    let mut mapping = make();
    let (mut last, mut published, mut nearest) = (mapping.mean().to_vec(), 0, f32::MIN);
    for at in 0..taught.learns.len() {
        taught.teach(&mut mapping, at);
        if mapping.mean() != last.as_slice() {
            (published, last) = (published + 1, mapping.mean().to_vec());
        }
        let served = directions(&mapping).into_iter().map(|(_, d)| d);
        let all = served.chain(std::iter::once(last.clone()));
        nearest = all.map(|d| cosine(&d, &repeated)).fold(nearest, f32::max);
    }
    (published, directions(&mapping).len(), nearest)
}

/// A memory that comes back every 2nd, 3rd or 5th arrival is one input for
/// as long as it keeps coming back (`recent`): it neither stops the centre
/// being published nor dominates anything published. Bounds: each new
/// memory counts once at its first arrival and every one counts alike, so
/// the centre is published at least once per `PUBLISH_AFTER` new memories
/// (less one for the last, unfinished, window); the repeated memory holds
/// one input's share of at most `PUBLISH_AFTER` or more that count alike,
/// so for inputs at right angles nothing published comes nearer to it than
/// `1 / sqrt(1 + 3/4) = 0.756`, the rule's bound for one input.
#[test]
fn a_memory_that_keeps_arriving_neither_stops_publication_nor_dominates() {
    for every in [0usize, 2, 3, 5] {
        let new = keeps_arriving(every).vectors.len();
        let fewest = new / PUBLISH_AFTER - 1;
        let (centres, units, nearest) = starved(grown, every);
        let shown = format!("every {every}: centre published {centres} times, {units} directions, nearest {nearest:.4}");
        println!("REPORT grown {shown}");
        assert!(centres >= fewest && nearest <= 0.756, "grown {shown}");
        let (centres, columns, nearest) = starved(sparse, every);
        let shown = format!("every {every}: centre published {centres} times, {columns} columns, nearest {nearest:.4}");
        println!("REPORT sparse {shown}");
        assert!(centres >= fewest && nearest <= 0.756, "sparse {shown}");
    }
}

/// The rows after every learn restore a mapping that re-emits them, saves
/// the same state and reads the same: nothing provisional is read.
fn only_published<M: Mapping + Codes + RowState>(
    make: impl Fn() -> M,
    taught: &Taught,
    probes: &[Vec<f32>],
) {
    let (mut mapping, template) = (make(), make());
    for at in 0..taught.learns.len() {
        taught.teach(&mut mapping, at);
        let rows = mapping.rows();
        let restored: M = from_rows(&template, &rows).expect("published rows restore");
        assert_eq!(restored.rows(), rows, "learn {at}: rows");
        assert_eq!(restored.save(), mapping.save(), "learn {at}: saved state");
        for (p, probe) in probes.iter().enumerate() {
            let context: Vec<&[f32]> = probes[..p % 3].iter().map(Vec::as_slice).collect();
            let read = |m: &M| {
                (
                    m.activate(probe, &context).values().to_vec(),
                    m.readout(probe, &context),
                    m.relation(probe, &context),
                    m.code(probe),
                )
            };
            assert_eq!(read(&mapping), read(&restored), "learn {at}: probe {p}");
        }
        assert_eq!(
            directions(&mapping),
            directions(&restored),
            "learn {at}: directions"
        );
    }
}

#[test]
fn reads_and_rows_are_the_published_state_after_every_learn() {
    let mut stream = Stream::new(9, 9);
    let probes: Vec<Vec<f32>> = (0..5).map(|_| vector(&mut stream)).collect();
    for seed in 0..6u64 {
        let shapes = [
            far(seed),
            clusters(seed, 0.3),
            near_three(seed, 3),
            copies(seed, 0.9),
            uses(seed),
            again(seed),
        ];
        for taught in &shapes {
            only_published(grown, taught, &probes);
            only_published(sparse, taught, &probes);
        }
    }
    let centre = vector(&mut stream);
    let members: Vec<Vec<f32>> = (0..10).map(|_| member(&centre, &mut stream)).collect();
    only_published(
        grown,
        &Taught::engine(members, &(0..10).collect::<Vec<_>>()),
        &probes,
    );
}

/// A memory that comes back while it still moves a vector (before that
/// vector is published) moves it no further: the grown units and the
/// sparse columns are as they were. (A grown unit is born only from enough
/// alike inputs, so the grown one first has a unit for `two`'s concept.)
#[test]
fn a_repeat_moves_nothing_it_already_moved() {
    let mut stream = Stream::new(41, 41);
    let (one, two) = (vector(&mut stream), vector(&mut stream));
    let (mut grown, mut sparse) = (grown(), sparse());
    let (far, near) = (vector(&mut stream), vector(&mut stream));
    for _ in 0..6 {
        alone(&mut grown, &member(&far, &mut stream));
        alone(&mut grown, &member(&near, &mut stream));
    }
    let two_grown = member(&near, &mut stream);
    for input in [&one, &two, &two] {
        alone(&mut sparse, input);
    }
    alone(&mut grown, &two_grown);
    alone(&mut grown, &two_grown);
    let units = |m: &Grown| -> Vec<(Vec<f32>, u64)> {
        let live = m.unit_population().slots.iter().flatten();
        live.map(|unit| (unit.centre.clone(), unit.won)).collect()
    };
    let (before, columns) = (units(&grown), sparse.live_feed().to_vec());
    assert!(!before.is_empty(), "the near concept has a unit");
    alone(&mut grown, &two_grown);
    alone(&mut sparse, &two);
    assert_eq!(units(&grown), before, "grown");
    assert_eq!(sparse.live_feed(), columns.as_slice(), "sparse");
}

fn alone<M: Mapping>(mapping: &mut M, input: &[f32]) {
    mapping.learn(&crate::v2::mapping::Event {
        input,
        context: &[],
        used: &[],
    });
}

/// A unit moved only by gravity toward published centres has no share and
/// is published at once: after training on overlapping concepts, single
/// events change published directions, each by a pull.
#[test]
fn one_event_moves_published_units_at_once() {
    let mut stream = Stream::new(31, 31);
    let centres: Vec<Vec<f32>> = (0..3).map(|_| vector(&mut stream)).collect();
    let mix = |a: &[f32], b: &[f32]| unit(a.iter().zip(b).map(|(x, y)| x + 0.8 * y).collect());
    let concepts = [
        centres[0].clone(),
        mix(&centres[0], &centres[1]),
        mix(&centres[1], &centres[2]),
    ];
    let mut vectors = Vec::new();
    for round in 0..8 {
        concepts
            .iter()
            .for_each(|c| vectors.push(near(c, 0.25 + 0.02 * round as f32, &mut stream)));
    }
    let taught = Taught::engine(vectors, &(0..24).collect::<Vec<_>>());
    let mut mapping = grown();
    (0..taught.learns.len()).for_each(|at| taught.teach(&mut mapping, at));
    let mut moved = 0;
    for n in 0..12 {
        let before = directions(&mapping);
        let input = near(&concepts[n % 3], 0.3, &mut stream);
        let used = near(&concepts[(n + 1) % 3], 0.3, &mut stream);
        let event = crate::v2::mapping::Event {
            input: &input,
            context: &[],
            used: &[used.as_slice()],
        };
        mapping.learn(&event);
        moved += usize::from(directions(&mapping) != before);
    }
    println!("REPORT {moved} of 12 single events changed a published direction");
    assert!(moved > 0, "no single event moved a published unit");
}
