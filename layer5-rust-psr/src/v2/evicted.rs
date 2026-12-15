//! Compact canonical base64 encoding for Format-5 journalled evictions.
//! Each `ContextSig` is 5 bytes (`len: u8`, `edges: u32` BE); each `ShapeKey`
//! victim is 7 bytes (`ContextSig`, `attach: u16` BE).
use super::shape::{ContextSig, ShapeKey, CONTEXT_KEY_BYTES, SHAPE_KEY_BYTES};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{de::Error as _, Deserialize, Deserializer, Serializer};

fn decode_b64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    let text = String::deserialize(deserializer)?;
    let bytes = STANDARD.decode(&text).map_err(D::Error::custom)?;
    if STANDARD.encode(&bytes) != text {
        return Err(D::Error::custom("non-canonical base64"));
    }
    Ok(bytes)
}

/// `evicted`: evicted shape keys in deterministic rank order.
pub(super) mod victims {
    use super::*;

    pub fn serialize<S: Serializer>(
        victims: &[ShapeKey],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut bytes = Vec::with_capacity(victims.len() * SHAPE_KEY_BYTES);
        for key in victims {
            bytes.extend_from_slice(&key.key());
        }
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<ShapeKey>, D::Error> {
        let bytes = decode_b64(deserializer)?;
        let mut rest = bytes.as_slice();
        let mut victims = Vec::new();
        while !rest.is_empty() {
            let (key, tail) = ShapeKey::read_key(rest).map_err(D::Error::custom)?;
            victims.try_reserve(1).map_err(D::Error::custom)?;
            victims.push(key);
            rest = tail;
        }
        Ok(victims)
    }
}

/// `dropped`: context signatures emptied by the victims.
pub(super) mod contexts {
    use super::*;

    pub fn serialize<S: Serializer>(
        contexts: &[ContextSig],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut bytes = Vec::with_capacity(contexts.len() * CONTEXT_KEY_BYTES);
        for context in contexts {
            bytes.extend_from_slice(&context.key());
        }
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<ContextSig>, D::Error> {
        let bytes = decode_b64(deserializer)?;
        let mut rest = bytes.as_slice();
        let mut contexts = Vec::new();
        while !rest.is_empty() {
            let (context, tail) = ContextSig::read_key(rest).map_err(D::Error::custom)?;
            contexts.try_reserve(1).map_err(D::Error::custom)?;
            contexts.push(context);
            rest = tail;
        }
        Ok(contexts)
    }
}
