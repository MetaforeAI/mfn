//! The arrival arms: layer 2 taught by memories arriving in conversations
//! (`conversation`), one learn per arrival, with no "used" report; beside
//! the use arm (the use bench's own stream, unchanged), arrival and use
//! mixed, and the controls that must fail. Each arm is one `Spec`; its
//! learning stream is built per seed and per number of P~Q events.
use super::arms::Cost;
use super::conversation::{self, Conversation, Generator, Order};
use super::data::Corpus;
use super::recall::{Cosine, Readout, Recall};
use super::world::{Use, World, RUN};
use mfn_layer2_dsr::v2::mapping::grown::{Grain, Grown, GrownConfig};
use mfn_layer2_dsr::v2::mapping::sparse::{Sparse, SparseConfig};
use mfn_layer2_dsr::v2::mapping::{Event, Mapping, Stream};
use std::time::Instant;

const MIX_DOMAIN: u64 = u64::from_le_bytes(*b"rb-mixed");
/// The engine's window (the newest 3 arrivals), and the two reported
/// beside it.
pub const DEFAULT_WINDOW: usize = 3;
pub const OTHER_WINDOWS: [usize; 2] = [1, 8];

/// One learn event as corpus indices.
#[derive(Debug, Clone)]
pub struct Learn {
    pub input: usize,
    pub context: Vec<usize>,
    pub used: Vec<usize>,
}

/// What an arrival's learn event carries, from what arrival offers: the
/// arriving vector as input and the window (the conversation's most recent
/// arrivals, oldest first).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fire {
    /// (a) context = window, used = window.
    Window,
    /// (b) context = window, used = nothing.
    Nothing,
    /// (c) context = nothing, used = window: what arrived together fires
    /// together, with no context to key it on.
    Together,
}

/// Which pair conversations an arrival arm is taught.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plant {
    Planted,
    /// Control: each conversation's partner side is a random topic.
    Shuffled,
    /// Control: P and Q arrive, never in one conversation.
    Apart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Build {
    /// The use bench's own events (no context), unchanged.
    Use,
    Arrival {
        fire: Fire,
        plant: Plant,
        order: Order,
    },
    /// Arrival and use events in one stream: with `sum`, `n` of each;
    /// without, `n - n / 2` P~Q arrivals and `n / 2` uses (`n` in all).
    Mixed {
        fire: Fire,
        sum: bool,
    },
    Cosine,
}

#[derive(Debug, Clone)]
pub struct Spec {
    pub name: String,
    pub role: &'static str,
    pub window: usize,
    pub build: Build,
    /// Run at every point of the curve, not only at the main one.
    pub curve: bool,
}

/// Every arrival arm's learn events for one conversation.
pub fn learns(conversation: &[usize], window: usize, fire: Fire) -> Vec<Learn> {
    let event = |t: usize| {
        let recent = conversation[t.saturating_sub(window)..t].to_vec();
        let (context, used) = match fire {
            Fire::Window => (recent.clone(), recent),
            Fire::Nothing => (recent, Vec::new()),
            Fire::Together => (Vec::new(), recent),
        };
        Learn {
            input: conversation[t],
            context,
            used,
        }
    };
    (0..conversation.len()).map(event).collect()
}

fn from_use(event: &Use) -> Learn {
    Learn {
        input: event.input,
        context: Vec::new(),
        used: event.used.clone(),
    }
}

/// What every stream of one seed draws from.
pub struct Setting<'a> {
    pub world: &'a World,
    pub topic_of: &'a [usize],
    pub seed: u64,
}

impl Setting<'_> {
    fn conversations(&self, window: usize, plant: Plant, per_pair: usize) -> Vec<Conversation> {
        let generator = Generator {
            world: self.world,
            topic_of: self.topic_of,
            window,
        };
        let (pairs, mut all) = generator.planted(per_pair, self.seed);
        let pairs = match plant {
            Plant::Planted => pairs,
            Plant::Shuffled => {
                conversation::shuffled_partners(self.world, self.topic_of, &pairs, self.seed)
            }
            Plant::Apart => conversation::apart(self.world, self.topic_of, &pairs),
        };
        all.splice(0..0, pairs);
        all
    }

    fn mixed(&self, window: usize, fire: Fire, sum: bool, per_pair: usize) -> Vec<Learn> {
        let (arrive, used) = if sum {
            (per_pair, per_pair)
        } else {
            (per_pair - per_pair / 2, per_pair / 2)
        };
        let conversations = self.conversations(window, Plant::Planted, arrive);
        let mut blocks: Vec<Vec<Learn>> = conversations
            .iter()
            .map(|c| learns(c, window, fire))
            .collect();
        let uses: Vec<Learn> = self
            .world
            .events(used, self.seed)
            .iter()
            .map(from_use)
            .collect();
        blocks.extend(uses.chunks(RUN).map(<[Learn]>::to_vec));
        let mut stream = Stream::new(self.seed ^ per_pair as u64, MIX_DOMAIN);
        stream.shuffle(&mut blocks);
        blocks.concat()
    }
}

impl Setting<'_> {
    /// The learn events of `spec` at `per_pair` P~Q events.
    pub fn stream(&self, spec: &Spec, per_pair: usize) -> Vec<Learn> {
        match spec.build {
            Build::Use => (self.world.events(per_pair, self.seed).iter())
                .map(from_use)
                .collect(),
            Build::Arrival { fire, plant, order } => {
                let conversations = self.conversations(spec.window, plant, per_pair);
                let arrived = conversation::arrived(conversations, order, self.seed);
                (arrived.iter())
                    .flat_map(|c| learns(c, spec.window, fire))
                    .collect()
            }
            Build::Mixed { fire, sum } => self.mixed(spec.window, fire, sum, per_pair),
            Build::Cosine => Vec::new(),
        }
    }
}

/// Teaches `mapping` every event; microseconds per learn.
fn teach<M: Mapping>(mapping: &mut M, corpus: &Corpus, events: &[Learn]) -> f64 {
    let vectors = |indices: &[usize]| -> Vec<&[f32]> {
        (indices.iter())
            .map(|&i| corpus.vectors[i].as_slice())
            .collect()
    };
    let started = Instant::now();
    for event in events {
        let (context, used) = (vectors(&event.context), vectors(&event.used));
        mapping.learn(&Event {
            input: &corpus.vectors[event.input],
            context: &context,
            used: &used,
        });
    }
    started.elapsed().as_secs_f64() * 1e6 / events.len().max(1) as f64
}

fn taught<M: Mapping + 'static>(mut mapping: M, corpus: &Corpus, events: &[Learn]) -> (M, Cost) {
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

/// What a taught `grown` mapping's units rest on (`Grown::grain`), and the
/// share of the stream's distinct inputs whose winning unit is published.
#[derive(Debug, Clone, Default)]
pub struct GrainSample {
    pub grain: Grain,
    pub won_by_published: f64,
}

impl GrainSample {
    fn of(mapping: &Grown, corpus: &Corpus, events: &[Learn]) -> Self {
        let mut inputs: Vec<usize> = (events.iter())
            .flat_map(|e| {
                std::iter::once(e.input)
                    .chain(e.context.iter().copied())
                    .chain(e.used.iter().copied())
            })
            .collect();
        inputs.sort_unstable();
        inputs.dedup();
        let won = (inputs.iter())
            .filter(|&&i| mapping.won_by_published(&corpus.vectors[i]) == Some(true))
            .count();
        Self {
            grain: mapping.grain(),
            won_by_published: won as f64 / inputs.len().max(1) as f64,
        }
    }
}

/// `grown` at its defaults, except the likeness threshold when
/// `ARRIVAL_RHO_BIRTH` sets one (for exploring on the tune split).
fn grown_config(dimensions: usize) -> GrownConfig {
    let defaults = GrownConfig::for_dimensions(dimensions);
    let Ok(value) = std::env::var("ARRIVAL_RHO_BIRTH") else {
        return defaults;
    };
    let rho_birth = value.parse().expect("ARRIVAL_RHO_BIRTH must be a number");
    GrownConfig {
        rho_birth,
        ..defaults
    }
}

/// The two mappings at their defaults (`grown`'s likeness threshold aside,
/// when `ARRIVAL_RHO_BIRTH` sets it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Grown,
    Sparse,
    /// The cosine control: no mapping.
    None,
}

impl Variant {
    pub fn name(self) -> &'static str {
        match self {
            Variant::Grown => "grown",
            Variant::Sparse => "sparse",
            Variant::None => "-",
        }
    }

    /// A mapping of this variant taught `events`, read through its readout.
    pub fn trained(
        self,
        corpus: &Corpus,
        events: &[Learn],
        seed: u64,
    ) -> (Box<dyn Recall>, Option<Cost>) {
        let dimensions = corpus.dimensions;
        let valid = "the bench's configurations are valid";
        match self {
            Variant::Grown => {
                let made = Grown::new(grown_config(dimensions), seed).expect(valid);
                let (made, mut cost) = taught(made, corpus, events);
                cost.grain = Some(GrainSample::of(&made, corpus, events));
                (Box::new(Readout(made)), Some(cost))
            }
            Variant::Sparse => {
                let made =
                    Sparse::new(SparseConfig::for_dimensions(dimensions), seed).expect(valid);
                let (made, cost) = taught(made, corpus, events);
                (Box::new(Readout(made)), Some(cost))
            }
            Variant::None => (Box::new(Cosine), None),
        }
    }
}
