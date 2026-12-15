//! Why an arrival arm learns what it learns (`arrival-why`, a diagnostic:
//! no verdict). For a few arms at `MAIN_EVENTS` P~Q events, on one split:
//! 1. what the learn events relate a paired topic's input to: each used
//!    item's class (the input's own topic, its partner, a loner, another
//!    paired topic) and the share of events with nothing used;
//! 2. where the probe's output points: for a held-out item of P with no
//!    context (the use bench's probe), the share of the top 10 from each
//!    class (P's own items, Q's, the loners', the other pairs') and the mean
//!    cosine of the output to each class's held-out items;
//! 3. what one learn costs: rows, bytes and journal bytes per learn;
//! 4. how the used items relate to the input, by class: sharing its
//!    strongest unit, centred cosine, code cosine, codes sharing a unit.
use super::arrival::{Learn, Setting, Spec, Variant};
use super::conversation::topics;
use super::data::Corpus;
use super::rank::cosine;
use super::relation::queries;
use super::world::World;
use super::{Part, MAIN_EVENTS};
use mfn_layer2_dsr::v2::mapping::grown::{Grown, GrownConfig};
use mfn_layer2_dsr::v2::mapping::{Codes, Event, Mapping};

const CLASSES: [&str; 4] = ["own", "partner", "loner", "other pair"];

/// The class of `topic` relative to a query from `source` toward `target`.
fn class(world: &World, source: usize, target: usize, topic: usize) -> usize {
    if topic == source {
        0
    } else if topic == target {
        1
    } else if world.loners.contains(&topic) {
        2
    } else {
        3
    }
}

fn partner(world: &World, topic: usize) -> Option<usize> {
    let pair = world.pairs.iter().find(|&&(p, q)| topic == p || topic == q);
    pair.map(|&(p, q)| if topic == p { q } else { p })
}

/// Shares of used items by class over the events whose input is of a paired
/// topic, then the share of those events with nothing used.
fn composition(events: &[Learn], world: &World, topic_of: &[usize]) -> [f64; 5] {
    let mut counts = [0.0f64; 5];
    let mut paired = 0.0f64;
    for event in events {
        let own = topic_of[event.input];
        let Some(target) = partner(world, own) else {
            continue;
        };
        paired += 1.0;
        if event.used.is_empty() {
            counts[4] += 1.0;
        }
        for &item in &event.used {
            counts[class(world, own, target, topic_of[item])] += 1.0;
        }
    }
    let used: f64 = counts[..4].iter().sum::<f64>().max(1.0);
    let mut out = [0.0; 5];
    (0..4).for_each(|c| out[c] = counts[c] / used);
    out[4] = counts[4] / paired.max(1.0);
    out
}

/// Top-10 shares and mean cosines by class, over every query of one seed.
fn pointing(
    recall: &dyn super::recall::Recall,
    corpus: &Corpus,
    world: &World,
    which: Part,
) -> [f64; 8] {
    let pool = world.pool(which);
    let all = queries(world, which);
    let mut out = [0.0f64; 8];
    for query in &all {
        let pattern = recall.recall(corpus, query.input, &[]);
        let mut scored: Vec<(f32, usize)> = (pool.iter())
            .filter(|&&(index, _)| index != query.input)
            .map(|&(index, topic)| (cosine(&pattern, &corpus.vectors[index]), topic))
            .collect();
        let mut sums = [(0.0f64, 0.0f64); 4];
        for &(score, topic) in &scored {
            let c = class(world, query.source, query.target, topic);
            sums[c] = (sums[c].0 + f64::from(score), sums[c].1 + 1.0);
        }
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        for &(_, topic) in scored.iter().take(10) {
            out[class(world, query.source, query.target, topic)] += 0.1;
        }
        (0..4).for_each(|c| out[4 + c] += sums[c].0 / sums[c].1.max(1.0));
    }
    out.iter_mut().for_each(|v| *v /= all.len() as f64);
    out
}

fn row(name: &str, values: &[f64]) {
    let cells: Vec<String> = values.iter().map(|v| format!("{v:.3}")).collect();
    println!("  {name:44} {}", cells.join(" "));
}

/// Per learn event of one stream taught to a fresh grown mapping: rows the
/// delta writes, their key and value bytes, the journal effect's bytes
/// (padded base64 plus about 24 per row, as `MappingEffect::json_bytes`
/// bounds it) and microseconds per learn with the delta computed.
fn journal_cost(corpus: &Corpus, events: &[Learn], seed: u64) -> [f64; 4] {
    use mfn_layer2_dsr::v2::mapping::RowState;
    let config = GrownConfig::for_dimensions(corpus.dimensions);
    let mut mapping = Grown::new(config, seed).expect("a valid configuration");
    let (mut rows, mut raw, mut json) = (0usize, 0usize, 0usize);
    let started = std::time::Instant::now();
    for event in events {
        let vectors = |indices: &[usize]| -> Vec<&[f32]> {
            indices
                .iter()
                .map(|&i| corpus.vectors[i].as_slice())
                .collect()
        };
        let (context, used) = (vectors(&event.context), vectors(&event.used));
        let before = mapping.clone();
        mapping.learn(&Event {
            input: &corpus.vectors[event.input],
            context: &context,
            used: &used,
        });
        let delta = mapping.delta(&before);
        rows += delta.put.len() + delta.delete.len();
        raw += delta.bytes();
        let encoded = |bytes: usize| bytes.div_ceil(3) * 4;
        let put = delta
            .put
            .iter()
            .map(|(k, v)| encoded(k.len()) + encoded(v.len()) + 24);
        json += put.sum::<usize>()
            + delta
                .delete
                .iter()
                .map(|k| encoded(k.len()) + 4)
                .sum::<usize>();
    }
    let count = events.len().max(1) as f64;
    let micros = started.elapsed().as_secs_f64() * 1e6 / count;
    [
        rows as f64 / count,
        raw as f64 / count,
        json as f64 / count,
        micros,
    ]
}

/// A grown mapping taught `events`.
fn taught(corpus: &Corpus, events: &[Learn], seed: u64) -> Grown {
    let config = GrownConfig::for_dimensions(corpus.dimensions);
    let mut mapping = Grown::new(config, seed).expect("a valid configuration");
    let vector = |i: usize| corpus.vectors[i].as_slice();
    for event in events {
        let context: Vec<&[f32]> = event.context.iter().map(|&i| vector(i)).collect();
        let used: Vec<&[f32]> = event.used.iter().map(|&i| vector(i)).collect();
        mapping.learn(&Event {
            input: vector(event.input),
            context: &context,
            used: &used,
        });
    }
    mapping
}

/// Cosine of two sparse codes (unit, strength).
fn code_cosine(a: &[(u32, f32)], b: &[(u32, f32)]) -> f64 {
    let shared = a.iter().flat_map(|&(u, x)| {
        let same = b.iter().filter(move |&&(v, _)| v == u);
        same.map(move |&(_, y)| f64::from(x * y))
    });
    let length = |c: &[(u32, f32)]| c.iter().map(|&(_, w)| f64::from(w * w)).sum::<f64>().sqrt();
    shared.sum::<f64>() / (length(a) * length(b)).max(1e-12)
}

/// The corpus vectors with their mean taken off.
fn centred(corpus: &Corpus) -> Vec<Vec<f32>> {
    let count = corpus.vectors.len() as f32;
    let mut mean = vec![0.0f32; corpus.dimensions];
    for vector in &corpus.vectors {
        mean.iter_mut()
            .zip(vector)
            .for_each(|(m, v)| *m += v / count);
    }
    let shift = |v: &Vec<f32>| v.iter().zip(&mean).map(|(x, m)| x - m).collect();
    corpus.vectors.iter().map(shift).collect()
}

/// For the used items of events whose input is paired, by class (own,
/// partner, loner), means of: the item sharing the input's strongest unit;
/// the centred cosine of item and input; their codes' cosine; their codes
/// sharing any unit. Twelve values, class fastest.
fn places(
    corpus: &Corpus,
    events: &[Learn],
    world: &World,
    topic_of: &[usize],
    seed: u64,
) -> [f64; 12] {
    let mapping = taught(corpus, events, seed);
    let shifted = centred(corpus);
    let code = |i: usize| mapping.code(&corpus.vectors[i]).unwrap_or_default();
    let (mut sums, mut counts) = ([0.0f64; 12], [0.0f64; 3]);
    for event in events {
        let own = topic_of[event.input];
        let Some(target) = partner(world, own) else {
            continue;
        };
        let input = code(event.input);
        for &item in &event.used {
            let (c, item_code) = (class(world, own, target, topic_of[item]).min(2), code(item));
            let overlap = code_cosine(&input, &item_code);
            let same = input.first().map(|f| f.0) == item_code.first().map(|f| f.0);
            let near = f64::from(cosine(&shifted[event.input], &shifted[item]));
            let values = [
                f64::from(u8::from(same)),
                near,
                overlap,
                f64::from(u8::from(overlap > 0.0)),
            ];
            (0..4).for_each(|v| sums[3 * v + c] += values[v]);
            counts[c] += 1.0;
        }
    }
    let mut out = [0.0; 12];
    (0..12).for_each(|i| out[i] = sums[i] / counts[i % 3].max(1.0));
    out
}

/// Tables 1 and 2, averaged over every seed.
fn events_and_probe(specs: &[Spec], corpus: &Corpus, worlds: &[(u64, World)], which: Part) {
    println!("1. used items of events whose input is paired, by class; then share of such events with nothing used");
    let mut second = Vec::new();
    for spec in specs {
        let (mut used, mut points) = ([0.0f64; 5], [0.0f64; 8]);
        for (seed, world) in worlds {
            let topic_of = topics(world, corpus.vectors.len());
            let events = stream(spec, world, &topic_of, *seed);
            let found = composition(&events, world, &topic_of);
            (0..5).for_each(|c| used[c] += found[c] / worlds.len() as f64);
            let (recall, _) = Variant::Grown.trained(corpus, &events, *seed);
            let found = pointing(recall.as_ref(), corpus, world, which);
            (0..8).for_each(|c| points[c] += found[c] / worlds.len() as f64);
        }
        row(&spec.name, &used);
        second.push((spec.name.clone(), points));
    }
    println!("2. probe (held-out P item, no context): top-10 share by class, then mean cosine to each class");
    for (name, points) in &second {
        row(name, points);
    }
}

fn stream(spec: &Spec, world: &World, topic_of: &[usize], seed: u64) -> Vec<Learn> {
    let setting = Setting {
        world,
        topic_of,
        seed,
    };
    setting.stream(spec, MAIN_EVENTS)
}

/// Prints the tables for `specs` (grown).
pub fn explain(specs: &[Spec], corpus: &Corpus, worlds: &[(u64, World)], which: Part) {
    println!("arrival-why at {MAIN_EVENTS} P~Q events, grown; classes {CLASSES:?}");
    events_and_probe(specs, corpus, worlds, which);
    println!("3. per learn (seed 0): delta rows, row bytes, journal effect bytes, microseconds");
    let (seed, world) = &worlds[0];
    let topic_of = topics(world, corpus.vectors.len());
    for spec in specs {
        let events = stream(spec, world, &topic_of, *seed);
        row(&spec.name, &journal_cost(corpus, &events, *seed));
    }
    println!("4. used items vs the input, own/partner/loner (mean over seeds): same strongest unit; centred cosine; code cosine; codes share a unit");
    for spec in specs {
        let mut found = [0.0f64; 12];
        for (seed, world) in worlds {
            let topic_of = topics(world, corpus.vectors.len());
            let events = stream(spec, world, &topic_of, *seed);
            let one = places(corpus, &events, world, &topic_of, *seed);
            (0..12).for_each(|c| found[c] += one[c] / worlds.len() as f64);
        }
        row(&spec.name, &found);
    }
}
