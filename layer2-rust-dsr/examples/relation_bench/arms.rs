//! Grown and sparse at their defaults, and their controls, built per seed.
use super::data::Corpus;
use super::recall::{teach, Cosine, ItemEdges, Readout, Recall, Window};
use super::world::{Use, World};
use mfn_layer2_dsr::v2::mapping::grown::{Grown, GrownConfig};
use mfn_layer2_dsr::v2::mapping::sparse::{Sparse, SparseConfig};
use mfn_layer2_dsr::v2::mapping::{Mapping, MappingError};
use std::rc::Rc;

/// What an arm cost to build: microseconds per learn, saved bytes, units;
/// for `grown` in the arrival bench also what its units rest on.
#[derive(Debug, Clone, Default)]
pub struct Cost {
    pub learn_us: f64,
    pub bytes: usize,
    pub units: usize,
    pub grain: Option<super::arrival::GrainSample>,
}

pub struct Built {
    pub name: &'static str,
    pub role: &'static str,
    pub recall: Rc<dyn Recall>,
    pub cost: Option<Cost>,
}

fn valid<M>(built: Result<M, MappingError>) -> M {
    built.expect("the bench's configurations are valid")
}

fn taught<M: Mapping>(mut mapping: M, corpus: &Corpus, events: &[Use]) -> (M, Cost) {
    let learn_us = teach(&mut mapping, corpus, events);
    let size = mapping.size();
    let cost = Cost {
        learn_us,
        bytes: size.bytes,
        units: size.units,
        grain: None,
    };
    (mapping, cost)
}

fn arm(name: &'static str, role: &'static str, read: Rc<dyn Recall>, cost: Option<Cost>) -> Built {
    Built {
        name,
        role,
        recall: read,
        cost,
    }
}

type Labels = (&'static str, [&'static str; 2]);
const VARIANTS: Labels = ("variant", ["grown", "sparse"]);
const SHUFFLED: Labels = (
    "control",
    ["grown shuffled partners", "sparse shuffled partners"],
);

fn mappings(corpus: &Corpus, events: &[Use], seed: u64, (role, names): Labels) -> Vec<Built> {
    let dimensions = corpus.dimensions;
    let grown = valid(Grown::new(GrownConfig::for_dimensions(dimensions), seed));
    let (grown, grown_cost) = taught(grown, corpus, events);
    let sparse = valid(Sparse::new(SparseConfig::for_dimensions(dimensions), seed));
    let (sparse, sparse_cost) = taught(sparse, corpus, events);
    vec![
        arm(names[0], role, Rc::new(Readout(grown)), Some(grown_cost)),
        arm(names[1], role, Rc::new(Readout(sparse)), Some(sparse_cost)),
    ]
}

/// The arms of conditions 1 to 3.
pub fn relation_arms(corpus: &Corpus, world: &World, events: &[Use], seed: u64) -> Vec<Built> {
    let mut arms = mappings(corpus, events, seed, VARIANTS);
    let shuffled = world.shuffled(events, seed);
    arms.extend(mappings(corpus, &shuffled, seed, SHUFFLED));
    arms.push(arm("cosine", "control", Rc::new(Cosine), None));
    let edges = Rc::new(ItemEdges::new(events, false));
    arms.push(arm("item edges", "control", edges, None));
    let nearest = Rc::new(ItemEdges::new(events, true));
    arms.push(arm("item edges + nearest item", "reference", nearest, None));
    arms
}

/// Each trained arm reads both the full context and the bounded control window.
pub fn carry_arms(corpus: &Corpus, events: &[Use], seed: u64) -> Vec<Built> {
    let mut arms = mappings(corpus, events, seed, VARIANTS);
    let labels = ["grown window-3", "sparse window-3"];
    for (i, name) in labels.into_iter().enumerate() {
        let window = Window(Rc::clone(&arms[i].recall));
        arms.push(arm(name, "control", Rc::new(window), None));
    }
    arms
}
