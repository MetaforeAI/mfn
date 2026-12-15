//! Every arrival-bench arm, probed with the use bench's own condition 1-3
//! samples (`relation::samples`: a held-out item of P, no context, Q's
//! held-out items wanted), plus two readings the use bench does not have:
//! the same input inside a conversation about its own topic, and the
//! recall of each loner (a distractor that co-arrived only by chance).
use super::arms::Cost;
use super::arrival::{
    Build, Fire, Learn, Plant, Setting, Spec, Variant, DEFAULT_WINDOW, OTHER_WINDOWS,
};
use super::conversation::{topics, Order};
use super::data::Corpus;
use super::rank::{judge, Sample, Tally};
use super::recall::Recall;
use super::relation::{queries, samples};
use super::world::World;
use super::{Part, CURVE, MAIN_EVENTS};
use mfn_layer2_dsr::v2::mapping::Stream;

const PROBE_DOMAIN: u64 = u64::from_le_bytes(*b"rb-aprob");
const FIRES: [(Fire, &str); 3] = [
    (Fire::Window, "(a) window"),
    (Fire::Nothing, "(b) nothing"),
    (Fire::Together, "(c) co-fire"),
];

fn spec(name: String, role: &'static str, window: usize, build: Build, curve: bool) -> Spec {
    Spec {
        name: format!("{name} w={window}"),
        role,
        window,
        build,
        curve,
    }
}

fn arrival(fire: Fire, plant: Plant, order: Order) -> Build {
    Build::Arrival { fire, plant, order }
}

/// One window's arrival arms and their two controls.
fn per_window(window: usize) -> Vec<Spec> {
    let mut out = Vec::new();
    for (fire, label) in FIRES {
        let planted = arrival(fire, Plant::Planted, Order::Original);
        out.push(spec(
            format!("arrival {label}"),
            "arrival",
            window,
            planted,
            true,
        ));
        let shuffled = arrival(fire, Plant::Shuffled, Order::Original);
        let name = format!("arrival {label} shuffled partners");
        out.push(spec(name, "control", window, shuffled, true));
        let apart = arrival(fire, Plant::Apart, Order::Original);
        let name = format!("arrival {label} no co-arrival");
        out.push(spec(name, "control", window, apart, true));
    }
    out
}

/// Every arm, fixed before the first test-split run.
pub fn specs() -> Vec<Spec> {
    let w = DEFAULT_WINDOW;
    let mut out = vec![spec("use only".into(), "use", w, Build::Use, true)];
    out.extend(per_window(w));
    for (fire, label) in FIRES {
        for (sum, how) in [(false, "same total"), (true, "sum")] {
            let name = format!("{label} + use, {how}");
            out.push(spec(name, "mixed", w, Build::Mixed { fire, sum }, true));
        }
    }
    for (fire, label) in FIRES {
        for (order, how) in [(Order::Reversed, "reversed"), (Order::Shuffled, "shuffled")] {
            let build = arrival(fire, Plant::Planted, order);
            let name = format!("arrival {label} order {how}");
            out.push(spec(name, "order", w, build, false));
        }
    }
    out.push(spec("cosine".into(), "control", w, Build::Cosine, false));
    OTHER_WINDOWS
        .iter()
        .for_each(|&window| out.extend(per_window(window)));
    out
}

/// The parts of names `ARRIVAL_ARMS` lists, and the variants
/// `ARRIVAL_VARIANTS` lists; `None` when unset (everything runs).
fn listed(name: &str) -> Option<Vec<String>> {
    let value = std::env::var(name).ok()?;
    Some(
        value
            .split(',')
            .map(|part| part.trim().to_string())
            .collect(),
    )
}

/// The arms an exploring run keeps (`ARRIVAL_ARMS`), and what was filtered.
pub fn chosen(specs: Vec<Spec>) -> (Vec<Spec>, serde_json::Value) {
    let (arms, variants) = (listed("ARRIVAL_ARMS"), listed("ARRIVAL_VARIANTS"));
    let keep = |spec: &Spec| {
        let parts = arms.as_ref();
        parts.is_none_or(|parts| parts.iter().any(|part| spec.name.contains(part.as_str())))
    };
    let kept = specs.into_iter().filter(keep).collect();
    let rho_birth = std::env::var("ARRIVAL_RHO_BIRTH").ok();
    let settings = serde_json::json!({"arms": arms, "variants": variants,
        "grown_rho_birth": rho_birth, "curve": curve()});
    (kept, settings)
}

/// The P~Q events of each curve: `ARRIVAL_CURVE` (comma-separated) when
/// set, else `CURVE`.
fn curve() -> Vec<usize> {
    let listed = listed("ARRIVAL_CURVE").map(|parts| {
        let number = |part: &String| part.parse().expect("ARRIVAL_CURVE lists numbers");
        parts.iter().map(number).collect()
    });
    listed.unwrap_or_else(|| CURVE.to_vec())
}

/// Whether `variant` runs (`ARRIVAL_VARIANTS`; every variant when unset).
fn runs(variant: Variant) -> bool {
    listed("ARRIVAL_VARIANTS").is_none_or(|list| list.iter().any(|v| v == variant.name()))
}

/// The arms `why` explains: use only, the three arrival forms and co-fire
/// with use, at the default window.
pub fn explained() -> Vec<Spec> {
    let wanted = [
        "use only w=3",
        "arrival (a) window w=3",
        "arrival (b) nothing w=3",
        "arrival (c) co-fire w=3",
        "(c) co-fire + use, sum w=3",
    ];
    let all = specs().into_iter();
    all.filter(|spec| wanted.contains(&spec.name.as_str()))
        .collect()
}

/// The input inside a conversation about its own topic: `window` other
/// held-out items of the input's topic as the context (left out of the
/// pool), Q's held-out items wanted.
fn in_conversation(
    recall: &dyn Recall,
    corpus: &Corpus,
    world: &World,
    which: Part,
    window: usize,
    seed: u64,
) -> Vec<Sample> {
    let pool = world.pool(which);
    let mut stream = Stream::new(seed ^ window as u64, PROBE_DOMAIN);
    let probe = |query: &super::relation::Query, stream: &mut Stream| {
        let members = world.members(query.source, which).iter().copied();
        let mut context: Vec<usize> = members.filter(|&i| i != query.input).collect();
        stream.shuffle(&mut context);
        context.truncate(window);
        let pattern = recall.recall(corpus, query.input, &context);
        context.push(query.input);
        let target = |topic: usize| topic == query.target;
        let foreign = |topic: usize| topic != query.source && topic != query.target;
        let found = judge(&pattern, &corpus.vectors, &pool, &context, target, foreign);
        found.expect("every partner has held-out items")
    };
    let all = queries(world, which);
    all.iter().map(|query| probe(query, &mut stream)).collect()
}

/// A held-out item of a paired topic X, no context; each loner's held-out
/// items wanted in turn (the loners co-arrive with X only as distractors).
fn false_relations(
    recall: &dyn Recall,
    corpus: &Corpus,
    world: &World,
    which: Part,
) -> Vec<Sample> {
    let pool = world.pool(which);
    let mut out = Vec::new();
    for query in queries(world, which) {
        let pattern = recall.recall(corpus, query.input, &[]);
        for &loner in &world.loners {
            let target = |topic: usize| topic == loner;
            let foreign = |topic: usize| topic != query.source && topic != loner;
            let found = judge(
                &pattern,
                &corpus.vectors,
                &pool,
                &[query.input],
                target,
                foreign,
            );
            out.push(found.expect("every loner has held-out items"));
        }
    }
    out
}

/// Per pair: learn events whose input is of P (or Q) with Q (or P) in its
/// context or used. Per (paired topic, loner): events relating the two.
/// And the number of learn events.
fn counts(events: &[Learn], world: &World, topic_of: &[usize]) -> [f64; 3] {
    let partner = |t: usize| {
        let pair = world.pairs.iter().find(|&&(p, q)| t == p || t == q);
        pair.map(|&(p, q)| if t == p { q } else { p })
    };
    let (mut related, mut chance) = (0usize, 0usize);
    for event in events {
        let own = topic_of[event.input];
        let mut near: Vec<usize> = event
            .context
            .iter()
            .chain(&event.used)
            .map(|&i| topic_of[i])
            .collect();
        near.sort_unstable();
        near.dedup();
        related += usize::from(partner(own).is_some_and(|q| near.contains(&q)));
        let loner = |t: &usize| world.loners.contains(t);
        chance += match (partner(own).is_some(), loner(&own)) {
            (true, _) => near.iter().filter(|t| loner(t)).count(),
            (false, true) => near.iter().filter(|&&t| partner(t).is_some()).count(),
            (false, false) => 0,
        };
    }
    let pairs = world.pairs.len() as f64;
    let combinations = 2.0 * pairs * world.loners.len() as f64;
    [
        related as f64 / pairs,
        chance as f64 / combinations,
        events.len() as f64,
    ]
}

/// One arm at one number of P~Q events, over every seed.
#[derive(Default)]
pub struct Point {
    pub primary: Tally,
    pub conversation: Tally,
    pub false_relation: Tally,
    pub costs: Vec<Cost>,
    /// Per seed: P~Q events per pair, chance events per (paired topic,
    /// loner), learn events.
    pub counts: Vec<[f64; 3]>,
}

pub struct ArmCurve {
    pub spec: Spec,
    pub variant: Variant,
    pub events: Vec<usize>,
    pub points: Vec<Point>,
}

/// Every seed's world with the topic of every corpus index.
pub struct Seeded<'a> {
    pub seed: u64,
    pub world: &'a World,
    pub topic_of: Vec<usize>,
}

fn point(
    spec: &Spec,
    variant: Variant,
    per_pair: usize,
    corpus: &Corpus,
    worlds: &[Seeded],
    which: Part,
) -> Point {
    let mut point = Point::default();
    for seeded in worlds {
        let (seed, world, topic_of) = (seeded.seed, seeded.world, &seeded.topic_of);
        let setting = Setting {
            world,
            topic_of,
            seed,
        };
        let events = setting.stream(spec, per_pair);
        let (recall, cost) = variant.trained(corpus, &events, seed);
        let recall = recall.as_ref();
        point
            .primary
            .seeds
            .push(samples(recall, corpus, world, which).0);
        let inside = in_conversation(recall, corpus, world, which, spec.window, seed);
        point.conversation.seeds.push(inside);
        point
            .false_relation
            .seeds
            .push(false_relations(recall, corpus, world, which));
        point.costs.extend(cost);
        point.counts.push(counts(&events, world, topic_of));
    }
    point
}

/// Every spec, both variants (cosine once), on `which`.
pub fn run(
    specs: Vec<Spec>,
    corpus: &Corpus,
    worlds: &[(u64, World)],
    which: Part,
) -> Vec<ArmCurve> {
    let size = corpus.vectors.len();
    let seeded: Vec<Seeded> = (worlds.iter())
        .map(|(seed, world)| Seeded {
            seed: *seed,
            world,
            topic_of: topics(world, size),
        })
        .collect();
    let mut out = Vec::new();
    for spec in specs {
        let variants: &[Variant] = match spec.build {
            Build::Cosine => &[Variant::None],
            _ => &[Variant::Grown, Variant::Sparse],
        };
        for &variant in variants.iter().filter(|&&v| v == Variant::None || runs(v)) {
            let events = if spec.curve {
                curve()
            } else {
                vec![MAIN_EVENTS]
            };
            eprintln!("arrival: {} {}", spec.name, variant.name());
            let points = (events.iter())
                .map(|&n| point(&spec, variant, n, corpus, &seeded, which))
                .collect();
            out.push(ArmCurve {
                spec: spec.clone(),
                variant,
                events,
                points,
            });
        }
    }
    out
}
