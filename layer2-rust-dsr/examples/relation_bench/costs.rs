//! Condition 5: time per learn, activate and readout, saved bytes and units.
use super::data::Corpus;
use super::recall::teach;
use super::relation::queries;
use super::world::World;
use super::Part;
use mfn_layer2_dsr::v2::mapping::grown::{Grown, GrownConfig};
use mfn_layer2_dsr::v2::mapping::sparse::{Sparse, SparseConfig};
use mfn_layer2_dsr::v2::mapping::Mapping;
use serde_json::{json, Value};
use std::time::Instant;

/// `[learn, activate, readout]` microseconds, bytes, units.
type Measured = ([f64; 3], usize, usize);

fn measure<M: Mapping>(
    mut mapping: M,
    corpus: &Corpus,
    world: &World,
    per_pair: usize,
    seed: u64,
) -> Measured {
    let learn = teach(&mut mapping, corpus, &world.events(per_pair, seed));
    let inputs: Vec<&[f32]> = queries(world, Part::Test)
        .iter()
        .map(|query| corpus.vectors[query.input].as_slice())
        .collect();
    let started = Instant::now();
    inputs.iter().for_each(|input| {
        std::hint::black_box(mapping.activate(input, &[]));
    });
    let activate = started.elapsed().as_secs_f64() * 1e6 / inputs.len() as f64;
    let started = Instant::now();
    inputs.iter().for_each(|input| {
        let _ = std::hint::black_box(mapping.readout(input, &[]));
    });
    let readout = started.elapsed().as_secs_f64() * 1e6 / inputs.len() as f64;
    let size = mapping.size();
    ([learn, activate, readout], size.bytes, size.units)
}

fn row(name: &str, measured: &[Measured]) -> Value {
    let mean = |field: &dyn Fn(&Measured) -> f64| {
        measured.iter().map(field).sum::<f64>() / measured.len() as f64
    };
    json!({
        "arm": name,
        "learn_us": mean(&|m| m.0[0]),
        "activate_us": mean(&|m| m.0[1]),
        "readout_us": mean(&|m| m.0[2]),
        "bytes": mean(&|m| m.1 as f64),
        "units": mean(&|m| m.2 as f64),
    })
}

/// Every seed's costs, averaged.
pub fn costs(corpus: &Corpus, worlds: &[(u64, World)], per_pair: usize) -> Value {
    let dimensions = corpus.dimensions;
    let (mut grown, mut sparse) = (vec![], vec![]);
    for (seed, world) in worlds {
        let seed = *seed;
        let made = Grown::new(GrownConfig::for_dimensions(dimensions), seed).expect("valid");
        grown.push(measure(made, corpus, world, per_pair, seed));
        let made = Sparse::new(SparseConfig::for_dimensions(dimensions), seed).expect("valid");
        sparse.push(measure(made, corpus, world, per_pair, seed));
    }
    json!([row("grown", &grown), row("sparse", &sparse)])
}
