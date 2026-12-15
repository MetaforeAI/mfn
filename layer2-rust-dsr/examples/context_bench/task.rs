//! The conjunctive task: topics, contexts, the arbitrary rule f(context,
//! topic) -> target topic, the learning events and the test queries.
use super::data::Split;
use mfn_layer2_dsr::v2::mapping::Stream;

const RULE_DOMAIN: u64 = u64::from_le_bytes(*b"cb-rule.");
const EVENT_DOMAIN: u64 = u64::from_le_bytes(*b"cb-event");
const QUERY_DOMAIN: u64 = u64::from_le_bytes(*b"cb-query");
/// Vectors in one context sample, and used patterns per learning event.
pub const CONTEXT_ITEMS: usize = 3;
pub const USED_ITEMS: usize = 2;

/// Which split of every cluster a step draws from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Learn,
    Tune,
    Test,
}

pub struct Task {
    pub topics: usize,
    pub contexts: usize,
    /// `rule[c][t]`: the target topic of input topic `t` under context `c`.
    pub rule: Vec<Vec<usize>>,
    /// Cluster splits: topics `0..topics`, then one cluster per context.
    pub splits: Vec<Split>,
}

/// One learning event or test query, as corpus indices.
pub struct Step {
    pub context_id: usize,
    pub topic: usize,
    pub input: usize,
    pub context: Vec<usize>,
    pub used: Vec<usize>,
}

/// A Latin-square rule relabelled by a seeded permutation: under each
/// context `t -> perm[(inverse[t] + shift_c) mod T]` with distinct shifts in
/// 1..T. So each context permutes the topics (the context alone says
/// nothing), each topic meets `contexts` distinct targets (the topic alone
/// narrows to 1 of `contexts`), and no target is ever the input's own topic.
///
/// # Panics
/// Unless `contexts < topics`.
pub fn rule(topics: usize, contexts: usize, seed: u64) -> Vec<Vec<usize>> {
    assert!(contexts < topics, "needs fewer contexts than topics");
    let mut stream = Stream::new(seed, RULE_DOMAIN);
    let mut permutation: Vec<usize> = (0..topics).collect();
    stream.shuffle(&mut permutation);
    let mut inverse = vec![0; topics];
    for (position, &topic) in permutation.iter().enumerate() {
        inverse[topic] = position;
    }
    let mut shifts: Vec<usize> = (1..topics).collect();
    stream.shuffle(&mut shifts);
    let target = |shift: usize, topic: usize| permutation[(inverse[topic] + shift) % topics];
    let shifts = &shifts[..contexts];
    shifts
        .iter()
        .map(|&shift| (0..topics).map(|topic| target(shift, topic)).collect())
        .collect()
}

fn part(split: &Split, part: Part) -> &[usize] {
    match part {
        Part::Learn => &split.learn,
        Part::Tune => &split.tune,
        Part::Test => &split.test,
    }
}

fn draw(pool: &[usize], count: usize, stream: &mut Stream) -> Vec<usize> {
    let mut picked = pool.to_vec();
    stream.shuffle(&mut picked);
    picked.truncate(count);
    picked
}

impl Task {
    pub fn members(&self, cluster: usize, which: Part) -> &[usize] {
        part(&self.splits[cluster], which)
    }

    /// The vectors every query of `which` is ranked against: that split of
    /// every topic (context clusters excluded), with their topics.
    pub fn pool(&self, which: Part) -> Vec<(usize, usize)> {
        let topic = |t: usize| self.members(t, which).iter().map(move |&index| (index, t));
        (0..self.topics).flat_map(topic).collect()
    }

    /// Every document of every cluster (topics and contexts, all splits),
    /// with its cluster: what layer 1 would hold and search.
    pub fn store(&self) -> Vec<(usize, usize)> {
        let mut store: Vec<(usize, usize)> = Vec::new();
        for (cluster, split) in self.splits.iter().enumerate() {
            let all = split.learn.iter().chain(&split.tune).chain(&split.test);
            store.extend(all.map(|&index| (index, cluster)));
        }
        store.sort_unstable();
        store
    }

    fn step(
        &self,
        context_id: usize,
        topic: usize,
        input: usize,
        which: Part,
        stream: &mut Stream,
    ) -> Step {
        let context_cluster = self.topics + context_id;
        let context = draw(self.members(context_cluster, which), CONTEXT_ITEMS, stream);
        let used = draw(
            self.members(self.rule[context_id][topic], which),
            USED_ITEMS,
            stream,
        );
        Step {
            context_id,
            topic,
            input,
            context,
            used,
        }
    }
}

impl Task {
    /// Every (context, topic, learn input) `epochs` times, each epoch shuffled.
    pub fn events(&self, epochs: usize, seed: u64) -> Vec<Step> {
        let mut stream = Stream::new(seed, EVENT_DOMAIN);
        let mut events = Vec::new();
        for _ in 0..epochs {
            let mut cells = self.cells(Part::Learn);
            stream.shuffle(&mut cells);
            let steps = cells
                .into_iter()
                .map(|(c, t, input)| self.step(c, t, input, Part::Learn, &mut stream));
            events.extend(steps.collect::<Vec<_>>());
        }
        events
    }

    fn cells(&self, which: Part) -> Vec<(usize, usize, usize)> {
        let mut cells = Vec::new();
        for c in 0..self.contexts {
            for t in 0..self.topics {
                cells.extend(self.members(t, which).iter().map(|&input| (c, t, input)));
            }
        }
        cells
    }

    /// One query per (context, topic, held-out input of `which`), with a
    /// context sample drawn from the same held-out split.
    pub fn queries(&self, which: Part, seed: u64) -> Vec<Step> {
        let mut stream = Stream::new(seed, QUERY_DOMAIN);
        let cells = self.cells(which);
        let step = |(c, t, input)| self.step(c, t, input, which, &mut stream);
        cells.into_iter().map(step).collect()
    }
}

impl Task {
    /// Refuses events that break the task: every embedding from the learn
    /// split, contexts from the context's cluster, used patterns from the
    /// rule's target topic. Held-out vectors never reach a mapping.
    pub fn audit(&self, events: &[Step]) -> Result<(), String> {
        for (number, event) in events.iter().enumerate() {
            let target = self.rule[event.context_id][event.topic];
            let context_cluster = self.topics + event.context_id;
            let inside = |cluster: usize, indices: &[usize]| {
                let learn = self.members(cluster, Part::Learn);
                indices.iter().all(|index| learn.contains(index))
            };
            let sound = inside(event.topic, &[event.input])
                && inside(context_cluster, &event.context)
                && inside(target, &event.used);
            if !sound {
                return Err(format!("event {number} breaks the task"));
            }
        }
        Ok(())
    }
}
