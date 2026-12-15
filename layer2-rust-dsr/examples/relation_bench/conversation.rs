//! The arrival arm's conversations: memories arriving in a seeded order,
//! with no "used" report. A pair conversation brings `SIDE` learn items of
//! P and `SIDE` of Q in a seeded order, with `DISTRACTORS` loner items at
//! seeded places; a loner conversation brings `2 * SIDE` items of one
//! loner. Conversations arrive one after another in a seeded order; the
//! window (what arrived most recently) never crosses a conversation.
//!
//! Equating with the use bench: a P~Q event is a learn event whose input is
//! of P (or Q) and whose window holds at least one item of Q (or P). A
//! pair's conversations are drawn until exactly `per_pair` such events
//! have arrived (the last conversation is cut after the arrival that
//! reaches it), so the P~Q event count equals the use bench's `per_pair`
//! at every window. A loner gets conversations until `per_pair` arrivals
//! have a same-loner item in their window, as the use bench gives each
//! loner `per_pair` self co-uses.
use super::world::World;
use super::Part;
use mfn_layer2_dsr::v2::mapping::Stream;

const CONVERSATION_DOMAIN: u64 = u64::from_le_bytes(*b"rb-convs");
const PARTNER_DOMAIN: u64 = u64::from_le_bytes(*b"rb-cpart");
const ORDER_DOMAIN: u64 = u64::from_le_bytes(*b"rb-cordr");
/// Items of each side in one pair conversation.
pub const SIDE: usize = 3;
/// Loner items arriving inside each pair conversation.
pub const DISTRACTORS: usize = 1;
/// The most conversations one pair may need (a guard, never reached).
const MOST_CONVERSATIONS: usize = 100_000;

/// Corpus indices in arrival order.
pub type Conversation = Vec<usize>;

/// The topic of every corpus index (every index is in one topic).
pub fn topics(world: &World, size: usize) -> Vec<usize> {
    let mut out = vec![usize::MAX; size];
    for topic in 0..super::world::TOPICS {
        for which in [Part::Learn, Part::Tune, Part::Test] {
            world
                .members(topic, which)
                .iter()
                .for_each(|&i| out[i] = topic);
        }
    }
    out
}

/// `count` distinct learn items of `topic`, seeded.
fn distinct(world: &World, topic: usize, count: usize, stream: &mut Stream) -> Vec<usize> {
    let mut pool = world.members(topic, Part::Learn).to_vec();
    stream.shuffle(&mut pool);
    pool.truncate(count);
    pool
}

/// Arrivals of `conversation` whose window (the `window` arrivals before
/// it) holds an item `related` to its own topic, for an input topic that
/// `counts`.
fn related_arrivals(
    conversation: &[usize],
    topic_of: &[usize],
    window: usize,
    counts: impl Fn(usize) -> bool,
    related: impl Fn(usize, usize) -> bool,
) -> Vec<bool> {
    let flags = conversation.iter().enumerate().map(|(t, &item)| {
        let own = topic_of[item];
        let start = t.saturating_sub(window);
        let near = conversation[start..t].iter();
        counts(own) && near.map(|&o| topic_of[o]).any(|other| related(own, other))
    });
    flags.collect()
}

/// `conversation` cut after the arrival that brings `flags` to `wanted`,
/// and how many flagged arrivals the kept part holds.
fn cut(mut conversation: Conversation, flags: &[bool], wanted: usize) -> (Conversation, usize) {
    let mut seen = 0;
    for (t, &flag) in flags.iter().enumerate() {
        seen += usize::from(flag);
        if seen == wanted {
            conversation.truncate(t + 1);
            return (conversation, seen);
        }
    }
    (conversation, seen)
}

/// The world, the corpus topics and the window every generator shares.
pub struct Generator<'a> {
    pub world: &'a World,
    pub topic_of: &'a [usize],
    pub window: usize,
}

impl Generator<'_> {
    /// One pair conversation before any cut: `SIDE` items of each side,
    /// shuffled, then `DISTRACTORS` loner items at seeded places.
    fn pair_conversation(&self, (p, q): (usize, usize), stream: &mut Stream) -> Conversation {
        let mut items = distinct(self.world, p, SIDE, stream);
        items.extend(distinct(self.world, q, SIDE, stream));
        stream.shuffle(&mut items);
        for _ in 0..DISTRACTORS {
            let loner = self.world.loners[stream.below(self.world.loners.len())];
            let item = distinct(self.world, loner, 1, stream)[0];
            items.insert(stream.below(items.len() + 1), item);
        }
        items
    }
}

impl Generator<'_> {
    /// A pair's conversations, holding exactly `per_pair` P~Q events.
    fn pair(
        &self,
        pair: (usize, usize),
        per_pair: usize,
        stream: &mut Stream,
    ) -> Vec<Conversation> {
        let (p, q) = pair;
        let partner = |a: usize, b: usize| (a, b) == (p, q) || (a, b) == (q, p);
        let mut out = Vec::new();
        let mut count = 0;
        while count < per_pair && out.len() < MOST_CONVERSATIONS {
            let conversation = self.pair_conversation(pair, stream);
            let flags = related_arrivals(
                &conversation,
                self.topic_of,
                self.window,
                |t| t == p || t == q,
                partner,
            );
            let (kept, gained) = cut(conversation, &flags, per_pair - count);
            count += gained;
            out.push(kept);
        }
        out
    }
}

impl Generator<'_> {
    /// A loner's conversations, holding exactly `per_pair` arrivals with
    /// another item of the loner in their window.
    fn loner(&self, loner: usize, per_pair: usize, stream: &mut Stream) -> Vec<Conversation> {
        let same = |a: usize, b: usize| a == b;
        let mut out = Vec::new();
        let mut count = 0;
        while count < per_pair && out.len() < MOST_CONVERSATIONS {
            let conversation = distinct(self.world, loner, 2 * SIDE, stream);
            let flags = related_arrivals(
                &conversation,
                self.topic_of,
                self.window,
                |t| t == loner,
                same,
            );
            let (kept, gained) = cut(conversation, &flags, per_pair - count);
            count += gained;
            out.push(kept);
        }
        out
    }

    /// Every pair's and loner's conversations, then the pair conversations
    /// alone (for the controls built from them), before the arrival order.
    pub fn planted(&self, per_pair: usize, seed: u64) -> (Vec<Conversation>, Vec<Conversation>) {
        let mut stream = Stream::new(seed ^ per_pair as u64, CONVERSATION_DOMAIN);
        let pairs: Vec<Conversation> = (self.world.pairs.iter())
            .flat_map(|&pair| self.pair(pair, per_pair, &mut stream))
            .collect();
        let loners: Vec<Conversation> = (self.world.loners.iter())
            .flat_map(|&loner| self.loner(loner, per_pair, &mut stream))
            .collect();
        (pairs, loners)
    }
}

/// The pair a conversation is about: the pair of its first paired item.
fn pair_of(world: &World, topic_of: &[usize], conversation: &[usize]) -> Option<(usize, usize)> {
    let topics = conversation.iter().map(|&item| topic_of[item]);
    let mut pairs = topics.filter_map(|t| world.pairs.iter().find(|&&(p, q)| t == p || t == q));
    pairs.next().copied()
}

/// The pair conversations with each conversation's partner side replaced
/// by items of one topic drawn uniformly from all topics (as the use
/// bench's shuffled partners draw): same lengths, places and distractors.
/// The kept side alternates between P and Q from one conversation to the
/// next.
pub fn shuffled_partners(
    world: &World,
    topic_of: &[usize],
    pairs: &[Conversation],
    seed: u64,
) -> Vec<Conversation> {
    let mut stream = Stream::new(seed, PARTNER_DOMAIN);
    let mut out = Vec::with_capacity(pairs.len());
    for (index, conversation) in pairs.iter().enumerate() {
        let Some((p, q)) = pair_of(world, topic_of, conversation) else {
            out.push(conversation.clone());
            continue;
        };
        let replaced = if index % 2 == 0 { q } else { p };
        let topic = stream.below(super::world::TOPICS);
        let fresh = |item: usize, stream: &mut Stream| {
            if topic_of[item] == replaced {
                distinct(world, topic, 1, stream)[0]
            } else {
                item
            }
        };
        out.push(
            conversation
                .iter()
                .map(|&item| fresh(item, &mut stream))
                .collect(),
        );
    }
    out
}

/// Each pair conversation split in two, one per side, each keeping its own
/// order; the distractors stay with the side that arrived first.
pub fn apart(world: &World, topic_of: &[usize], pairs: &[Conversation]) -> Vec<Conversation> {
    let mut out = Vec::new();
    for conversation in pairs {
        let Some((p, q)) = pair_of(world, topic_of, conversation) else {
            out.push(conversation.clone());
            continue;
        };
        let first = conversation
            .iter()
            .map(|&i| topic_of[i])
            .find(|&t| t == p || t == q);
        let second = if first == Some(p) { q } else { p };
        let (other, mine): (Vec<usize>, Vec<usize>) =
            conversation.iter().partition(|&&i| topic_of[i] == second);
        out.extend([mine, other].into_iter().filter(|c| !c.is_empty()));
    }
    out
}

/// The order within each conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Original,
    Reversed,
    Shuffled,
}

/// `conversations` in a seeded arrival order, each in `order` inside.
pub fn arrived(mut conversations: Vec<Conversation>, order: Order, seed: u64) -> Vec<Conversation> {
    let mut stream = Stream::new(seed, ORDER_DOMAIN);
    stream.shuffle(&mut conversations);
    for conversation in &mut conversations {
        match order {
            Order::Original => {}
            Order::Reversed => conversation.reverse(),
            Order::Shuffled => stream.shuffle(conversation),
        }
    }
    conversations
}
