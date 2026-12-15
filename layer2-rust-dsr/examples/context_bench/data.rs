//! The vectors, their seeded balanced clusters, and each cluster's split into
//! learn, tune and test vectors.
use anyhow::{bail, Context, Result};
use mfn_layer2_dsr::v2::mapping::Stream;
use serde::Deserialize;

const CLUSTER_DOMAIN: u64 = u64::from_le_bytes(*b"cb-clust");
const SPLIT_DOMAIN: u64 = u64::from_le_bytes(*b"cb-split");
const ITERATIONS: usize = 30;

#[derive(Deserialize)]
struct File {
    docs: Vec<Vec<f32>>,
}

/// The document vectors as given (queries in the file are not used).
pub struct Corpus {
    pub vectors: Vec<Vec<f32>>,
    pub dimensions: usize,
}

pub fn load(path: &str) -> Result<Corpus> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    let file: File = serde_json::from_str(&text).context("parsing the vectors file")?;
    let dimensions = file.docs.first().map_or(0, Vec::len);
    if dimensions == 0 || file.docs.iter().any(|vector| vector.len() != dimensions) {
        bail!("every document vector must have the same, non-zero length");
    }
    if file.docs.iter().flatten().any(|value| !value.is_finite()) {
        bail!("non-finite value in a document vector");
    }
    Ok(Corpus {
        vectors: file.docs,
        dimensions,
    })
}

/// One cluster's members, split 1/2 learn, 1/4 tune, the rest test.
pub struct Split {
    pub learn: Vec<usize>,
    pub tune: Vec<usize>,
    pub test: Vec<usize>,
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn unit(mut vector: Vec<f32>) -> Vec<f32> {
    let length = dot(&vector, &vector).sqrt();
    if length > 0.0 {
        vector.iter_mut().for_each(|value| *value /= length);
    }
    vector
}

/// The corpus minus its mean, at unit length: the space the clusters live in.
fn centred(corpus: &Corpus) -> Vec<Vec<f32>> {
    let count = corpus.vectors.len() as f32;
    let mut mean = vec![0.0f32; corpus.dimensions];
    for vector in &corpus.vectors {
        mean.iter_mut()
            .zip(vector)
            .for_each(|(m, v)| *m += v / count);
    }
    let shifted = corpus.vectors.iter().map(|vector| {
        let difference = vector.iter().zip(&mean).map(|(v, m)| v - m).collect();
        unit(difference)
    });
    shifted.collect()
}

/// Farthest-first starting centres from a seeded first pick.
fn starting_centres(points: &[Vec<f32>], k: usize, stream: &mut Stream) -> Vec<Vec<f32>> {
    let mut centres = vec![points[stream.below(points.len())].clone()];
    while centres.len() < k {
        let closeness = |point: &Vec<f32>| {
            let best = centres.iter().map(|centre| dot(point, centre));
            best.fold(f32::NEG_INFINITY, f32::max)
        };
        let farthest = (0..points.len())
            .min_by(|&a, &b| closeness(&points[a]).total_cmp(&closeness(&points[b])))
            .expect("points are not empty");
        centres.push(points[farthest].clone());
    }
    centres
}

/// Every point to a centre, best similarities first, no centre over capacity.
fn assign(points: &[Vec<f32>], centres: &[Vec<f32>]) -> Vec<usize> {
    let capacity = points.len().div_ceil(centres.len());
    let mut pairs: Vec<(f32, usize, usize)> = Vec::with_capacity(points.len() * centres.len());
    for (point, vector) in points.iter().enumerate() {
        for (centre, mean) in centres.iter().enumerate() {
            pairs.push((dot(vector, mean), point, centre));
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut labels = vec![usize::MAX; points.len()];
    let mut load = vec![0usize; centres.len()];
    for (_, point, centre) in pairs {
        if labels[point] == usize::MAX && load[centre] < capacity {
            labels[point] = centre;
            load[centre] += 1;
        }
    }
    labels
}

fn recentre(points: &[Vec<f32>], labels: &[usize], k: usize) -> Vec<Vec<f32>> {
    let mut sums = vec![vec![0.0f32; points[0].len()]; k];
    for (point, &label) in points.iter().zip(labels) {
        sums[label].iter_mut().zip(point).for_each(|(s, v)| *s += v);
    }
    sums.into_iter().map(unit).collect()
}

/// Seeded balanced spherical k-means on the centred corpus: cluster sizes
/// differ by at most one. Returns each cluster's members, ascending.
pub fn clusters(corpus: &Corpus, k: usize, seed: u64) -> Vec<Vec<usize>> {
    let points = centred(corpus);
    let mut stream = Stream::new(seed, CLUSTER_DOMAIN);
    let mut centres = starting_centres(&points, k, &mut stream);
    let mut labels = assign(&points, &centres);
    for _ in 0..ITERATIONS {
        centres = recentre(&points, &labels, k);
        let next = assign(&points, &centres);
        if next == labels {
            break;
        }
        labels = next;
    }
    let mut members = vec![Vec::new(); k];
    for (point, &label) in labels.iter().enumerate() {
        members[label].push(point);
    }
    members
}

/// Each cluster's members shuffled by `seed`, then split.
pub fn splits(members: &[Vec<usize>], seed: u64) -> Vec<Split> {
    let mut stream = Stream::new(seed, SPLIT_DOMAIN);
    let split = |cluster: &Vec<usize>, stream: &mut Stream| {
        let mut shuffled = cluster.clone();
        stream.shuffle(&mut shuffled);
        let (learn_end, tune_end) = (shuffled.len() / 2, shuffled.len() * 3 / 4);
        Split {
            learn: shuffled[..learn_end].to_vec(),
            tune: shuffled[learn_end..tune_end].to_vec(),
            test: shuffled[tune_end..].to_vec(),
        }
    };
    members
        .iter()
        .map(|cluster| split(cluster, &mut stream))
        .collect()
}
