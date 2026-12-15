//! Long repetition: replaying one fixed set of events many times must not
//! erode what the first epochs built. Unit count and conjunctive accuracy
//! after many epochs stay within a stated tolerance of their values after
//! the first few. Run on the original data (loose clusters, three taught
//! members each) and on concepts (tight clusters, four taught members).
use super::{grown, vector, DIMENSIONS};
use crate::v2::mapping::{Event, Mapping, Stream};

const CLUSTERS: usize = 8;
const EARLY_EPOCHS: usize = 4;
const LATE_EPOCHS: usize = 150;
/// The late unit count may fall at most this share below the early one.
const UNIT_TOLERANCE: f32 = 0.15;
/// The late accuracy may fall at most this far below the early one.
const ACCURACY_TOLERANCE: f32 = 0.1;
/// One target of four.
const CHANCE: f32 = 0.25;

/// How the clusters are drawn: each member is the cluster's direction plus
/// `noise` times a seeded unit vector; the first half of the `members` are
/// taught, the rest held out.
#[derive(Clone, Copy)]
struct Data {
    noise: f32,
    members: usize,
}

/// The original data: members at cosine about 0.58 to their cluster's
/// direction (pairwise about 0.33, as far apart as a pool's members), three
/// taught per cluster.
const LOOSE: Data = Data {
    noise: 1.4,
    members: 6,
};
/// Concepts: members at cosine about 0.86, four taught per cluster.
const CONCEPTS: Data = Data {
    noise: 0.6,
    members: 8,
};

/// Clustered unit vectors: a seeded direction per cluster plus noise.
struct Space {
    data: Data,
    directions: Vec<Vec<f32>>,
    members: Vec<Vec<Vec<f32>>>,
}

fn noisy(direction: &[f32], noise: f32, stream: &mut Stream) -> Vec<f32> {
    let offset = vector(stream);
    let mut values: Vec<f32> = (direction.iter().zip(&offset))
        .map(|(d, n)| d + noise * n)
        .collect();
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    values.iter_mut().for_each(|v| *v /= length);
    values
}

impl Space {
    fn new(seed: u64, data: Data) -> Self {
        let mut stream = Stream::new(seed, seed);
        let directions: Vec<Vec<f32>> = (0..CLUSTERS).map(|_| vector(&mut stream)).collect();
        let draw = |d: &Vec<f32>, stream: &mut Stream| -> Vec<Vec<f32>> {
            (0..data.members)
                .map(|_| noisy(d, data.noise, stream))
                .collect()
        };
        let members = directions.iter().map(|d| draw(d, &mut stream)).collect();
        Self {
            data,
            directions,
            members,
        }
    }

    /// (input cluster, context cluster, target cluster, member): the first
    /// four clusters are topics, the last four contexts; the target is an
    /// arbitrary function of the pair.
    fn cells(&self) -> Vec<(usize, usize, usize, usize)> {
        let mut cells = Vec::new();
        for topic in 0..4 {
            for context in 4..CLUSTERS {
                let target = (topic + context) % 4;
                cells.extend((0..self.data.members / 2).map(|m| (topic, context, target, m)));
            }
        }
        cells
    }
}

impl Space {
    fn teach<M: Mapping>(&self, mapping: &mut M, epochs: usize) {
        for _ in 0..epochs {
            for (topic, context, target, member) in self.cells() {
                let next = (member + 1) % self.data.members;
                let items = [&self.members[context][member], &self.members[context][next]];
                mapping.learn(&Event {
                    input: &self.members[topic][member],
                    context: &items.map(Vec::as_slice),
                    used: &[self.members[target][member].as_slice()],
                });
            }
        }
    }

    /// Share of cells whose readout, under the context, is nearest (cosine)
    /// to the target cluster's direction among the topic directions.
    fn accuracy<M: Mapping>(&self, mapping: &M) -> f32 {
        let cells = self.cells();
        let last = self.data.members - 1;
        let right = cells.iter().filter(|&&(topic, context, target, member)| {
            let held_out = &self.members[topic][last - member];
            let items = [self.members[context][last - member].as_slice()];
            let pattern = mapping.readout(held_out, &items).expect("checked");
            let score = |cluster: usize| -> f32 {
                let direction = &self.directions[cluster];
                pattern.iter().zip(direction).map(|(a, b)| a * b).sum()
            };
            (0..4).all(|other| other == target || score(target) > score(other))
        });
        right.count() as f32 / cells.len() as f32
    }
}

/// Units and accuracy after the early epochs and after the late ones.
struct Run {
    units: (usize, usize),
    accuracy: (f32, f32),
}

fn repeated(data: Data) -> Run {
    let space = Space::new(31, data);
    assert_eq!(space.directions[0].len(), DIMENSIONS);
    let mut mapping = grown();
    space.teach(&mut mapping, EARLY_EPOCHS);
    let early = (mapping.size().units, space.accuracy(&mapping));
    space.teach(&mut mapping, LATE_EPOCHS - EARLY_EPOCHS);
    let late = (mapping.size().units, space.accuracy(&mapping));
    Run {
        units: (early.0, late.0),
        accuracy: (early.1, late.1),
    }
}

/// Nothing the early epochs built is eroded by the late ones.
fn holds(run: &Run, shown: &str) {
    let floor = run.units.0 as f32 * (1.0 - UNIT_TOLERANCE);
    assert!(run.units.1 as f32 >= floor, "units fell: {shown}");
    let accuracy = run.accuracy.0 - ACCURACY_TOLERANCE;
    assert!(run.accuracy.1 >= accuracy, "accuracy fell: {shown}");
}

/// Concepts of four taught members: learned above chance in the early
/// epochs and kept. (Measured early and late: 0.375 and 0.375 while every
/// repeat moved what it won; 0.328 and 0.344 since an input moves a vector
/// once per publication; 0.453 and 0.469 with 9 units since a unit is born
/// only from 4 alike inputs and an input no unit covers teaches nothing.)
#[test]
fn grown_holds_its_units_and_accuracy_under_long_repetition() {
    let run = repeated(CONCEPTS);
    let shown = format!("units {:?}, accuracy {:?}", run.units, run.accuracy);
    println!("REPORT concepts {shown}");
    assert!(run.accuracy.0 > CHANCE + 0.05, "learned: {shown}");
    holds(&run, &shown);
}

/// The original data, which this test asserted was learned (early accuracy
/// above 0.5) while units that one or two inputs shaped were published.
/// Each cluster is taught through three members, fewer than
/// `PUBLISH_AFTER`, and its members are as far apart as a pool's: no
/// cluster's unit rests on four inputs, so at most one unit is published
/// and the conjunction is not learned (accuracy at or below chance, 0.0833
/// early and late with 1 unit since a unit is born only from 4 alike
/// inputs; 0.0625 before; 0.0417 and 0.1458 with 1 then 4 units before an
/// input moved a vector once per publication). Nothing is eroded either.
#[test]
fn grown_on_loose_clusters_learns_nothing_under_long_repetition() {
    let run = repeated(LOOSE);
    let shown = format!("units {:?}, accuracy {:?}", run.units, run.accuracy);
    println!("REPORT loose {shown}");
    assert!(run.units.0 <= 1 && run.units.1 <= 1, "units: {shown}");
    assert!(
        run.accuracy.0 <= CHANCE && run.accuracy.1 <= CHANCE,
        "accuracy: {shown}"
    );
    holds(&run, &shown);
}
