//! One JSON parse, rejecting ambiguous duplicate keys at every nesting level and
//! bounding bytes, depth, collection entries and the whole value tree. The reader
//! (`strict_json`) and every writer of a frame (`check_frame`, through
//! `frame_json`) run this same parse, so a frame a writer admits is a frame the
//! reader accepts.
use super::{ContractError, Result, MAX_FRAME_BYTES};
use serde::{
    de::{self, DeserializeOwned, DeserializeSeed, MapAccess, SeqAccess, Visitor},
    Deserializer,
};
use serde_json::{Map, Number, Value};
use std::{collections::BTreeSet, fmt};

/// Values in one frame's tree, every number, string, collection and null one each.
pub const MAX_JSON_NODES: usize = 65_536;
/// Elements of one array, inclusive: an array of exactly this many is accepted.
pub const MAX_JSON_ARRAY: usize = 8_192;
/// Entries of one object, inclusive.
pub const MAX_JSON_OBJECT: usize = 128;
/// Nesting of arrays and objects, inclusive.
pub const MAX_JSON_DEPTH: u32 = 32;

/// Why a body is refused: past the byte bound, past another bound, or not
/// unambiguous JSON.
enum Refusal {
    Bytes,
    Bounds,
    Invalid,
}

/// The reader. A body past the byte bound is `PayloadTooLarge`; any other
/// refusal, a collection or node bound included, is `InvalidJson`.
pub fn strict_json<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    let value = parse::<true>(body).map_err(|refusal| match refusal {
        Refusal::Bytes => ContractError::PayloadTooLarge,
        Refusal::Bounds | Refusal::Invalid => ContractError::InvalidJson,
    })?;
    serde_json::from_value(value).map_err(|_| ContractError::InvalidJson)
}

/// The writer's check of an encoded frame body: the reader's own parse with the
/// values discarded. A body past any bound is `PayloadTooLarge`.
pub fn check_frame(body: &[u8]) -> Result<()> {
    parse::<false>(body)
        .map(drop)
        .map_err(|refusal| match refusal {
            Refusal::Bytes | Refusal::Bounds => ContractError::PayloadTooLarge,
            Refusal::Invalid => ContractError::InvalidJson,
        })
}

/// With `KEEP` the parsed tree; without it `Null`, after checking the same bounds.
fn parse<const KEEP: bool>(body: &[u8]) -> std::result::Result<Value, Refusal> {
    if body.is_empty() || body.len() > MAX_FRAME_BYTES {
        return Err(Refusal::Bytes);
    }
    validate_depth(body).map_err(|_| Refusal::Bounds)?;
    let mut budget = Budget {
        nodes: MAX_JSON_NODES,
        exceeded: false,
    };
    let mut deserializer = serde_json::Deserializer::from_slice(body);
    let parsed = Strict::<KEEP>(&mut budget)
        .deserialize(&mut deserializer)
        .and_then(|value| deserializer.end().map(|()| value));
    match parsed {
        Ok(Unique(value)) => Ok(value),
        Err(_) if budget.exceeded => Err(Refusal::Bounds),
        Err(_) => Err(Refusal::Invalid),
    }
}

struct Unique(Value);

/// Nodes left, and whether a bound refused the body.
struct Budget {
    nodes: usize,
    exceeded: bool,
}

impl Budget {
    fn bound<E: de::Error>(&mut self, what: &'static str) -> E {
        self.exceeded = true;
        E::custom(what)
    }
}

struct Strict<'a, const KEEP: bool>(&'a mut Budget);

impl<'de, const KEEP: bool> DeserializeSeed<'de> for Strict<'_, KEEP> {
    type Value = Unique;
    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Unique, D::Error> {
        if self.0.nodes == 0 {
            return Err(self.0.bound("JSON node budget exhausted"));
        }
        self.0.nodes -= 1;
        deserializer.deserialize_any(self)
    }
}

impl<'de, const KEEP: bool> Visitor<'de> for Strict<'_, KEEP> {
    type Value = Unique;
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("unambiguous JSON")
    }
    fn visit_bool<E: de::Error>(self, value: bool) -> std::result::Result<Unique, E> {
        Ok(kept::<KEEP>(|| Value::Bool(value)))
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> std::result::Result<Unique, E> {
        Ok(kept::<KEEP>(|| Value::Number(value.into())))
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<Unique, E> {
        Ok(kept::<KEEP>(|| Value::Number(value.into())))
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> std::result::Result<Unique, E> {
        let number = Number::from_f64(value).ok_or_else(|| E::custom("non-finite number"))?;
        Ok(kept::<KEEP>(|| Value::Number(number)))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> std::result::Result<Unique, E> {
        Ok(kept::<KEEP>(|| Value::String(value.into())))
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Unique, E> {
        Ok(Unique(Value::Null))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, sequence: A) -> std::result::Result<Unique, A::Error> {
        array::<KEEP, A>(sequence, self.0)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Unique, A::Error> {
        object::<KEEP, A>(map, self.0)
    }
}

fn kept<const KEEP: bool>(value: impl FnOnce() -> Value) -> Unique {
    Unique(if KEEP { value() } else { Value::Null })
}

fn array<'de, const KEEP: bool, A: SeqAccess<'de>>(
    mut sequence: A,
    budget: &mut Budget,
) -> std::result::Result<Unique, A::Error> {
    let (mut values, mut count) = (Vec::new(), 0_usize);
    while let Some(Unique(value)) = sequence.next_element_seed(Strict::<KEEP>(budget))? {
        if count >= MAX_JSON_ARRAY {
            return Err(budget.bound("JSON array limit"));
        }
        count += 1;
        if KEEP {
            values.try_reserve(1).map_err(de::Error::custom)?;
            values.push(value);
        }
    }
    Ok(Unique(Value::Array(values)))
}

fn object<'de, const KEEP: bool, A: MapAccess<'de>>(
    mut map: A,
    budget: &mut Budget,
) -> std::result::Result<Unique, A::Error> {
    let (mut values, mut keys) = (Map::new(), BTreeSet::new());
    while let Some(key) = map.next_key::<String>()? {
        let (count, seen) = if KEEP {
            (values.len(), values.contains_key(&key))
        } else {
            (keys.len(), keys.contains(&key))
        };
        if count >= MAX_JSON_OBJECT {
            return Err(budget.bound("JSON object limit"));
        }
        if seen {
            return Err(de::Error::custom("duplicate JSON key"));
        }
        let Unique(value) = map.next_value_seed(Strict::<KEEP>(budget))?;
        if KEEP {
            values.insert(key, value);
        } else {
            keys.insert(key);
        }
    }
    Ok(Unique(Value::Object(values)))
}

fn validate_depth(body: &[u8]) -> Result<()> {
    let (mut depth, mut quoted, mut escaped) = (0_u32, false, false);
    for &byte in body {
        if escaped {
            escaped = false;
            continue;
        }
        if quoted && byte == b'\\' {
            escaped = true;
            continue;
        }
        if byte == b'"' {
            quoted = !quoted;
            continue;
        }
        if quoted {
            continue;
        }
        match byte {
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth > MAX_JSON_DEPTH {
            return Err(ContractError::InvalidJson);
        }
    }
    Ok(())
}
