//! MFN-CI2 intent encoding. Numeric types come from normalized typed payloads,
//! never from raw request spelling. See docs/contracts/v2-intent.md.
use super::{ContractError, Result, MAX_FRAME_BYTES};
use serde_json::{Number, Value};
use sha2::{Digest, Sha256};
use std::io::{self, Write};

const PREFIX: &[u8] = b"MFN-CI2\0";

/// Streaming hashing avoids a second frame-sized serialization allocation.
pub fn canonical_intent_hash(value: &Value) -> Result<[u8; 32]> {
    let mut output = HashWriter {
        hash: Sha256::new(),
        bytes: 0,
        exceeded: false,
    };
    output
        .write_all(PREFIX)
        .map_err(|_| ContractError::PayloadTooLarge)?;
    let result = encode(value, &mut output, 0);
    if output.exceeded {
        return Err(ContractError::PayloadTooLarge);
    }
    result.map_err(|_| ContractError::Serialization)?;
    Ok(output.hash.finalize().into())
}

fn encode(value: &Value, output: &mut impl Write, depth: u8) -> io::Result<()> {
    if depth > 32 {
        return Err(io::Error::other("intent depth exceeds 32"));
    }
    match value {
        Value::Null => output.write_all(&[0]),
        Value::Bool(false) => output.write_all(&[1]),
        Value::Bool(true) => output.write_all(&[2]),
        Value::Number(value) => number(value, output),
        Value::String(value) => string(value, output),
        Value::Array(values) => {
            header(7, values.len(), output)?;
            for value in values {
                encode(value, output, depth + 1)?;
            }
            Ok(())
        }
        Value::Object(values) => {
            header(8, values.len(), output)?;
            let mut keys: Vec<_> = values.keys().collect();
            keys.sort_unstable_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
            for key in keys {
                string(key, output)?;
                encode(&values[key], output, depth + 1)?;
            }
            Ok(())
        }
    }
}

fn header(tag: u8, length: usize, output: &mut impl Write) -> io::Result<()> {
    let length = u32::try_from(length).map_err(io::Error::other)?;
    output.write_all(&[tag])?;
    output.write_all(&length.to_be_bytes())
}

fn string(value: &str, output: &mut impl Write) -> io::Result<()> {
    header(6, value.len(), output)?;
    output.write_all(value.as_bytes())
}

fn number(value: &Number, output: &mut impl Write) -> io::Result<()> {
    let (tag, bytes) = if let Some(value) = value.as_u64() {
        (4, value.to_be_bytes())
    } else if let Some(value) = value.as_i64() {
        (3, value.to_be_bytes())
    } else {
        let value = value
            .as_f64()
            .ok_or_else(|| io::Error::other("invalid number"))?;
        if !value.is_finite() {
            return Err(io::Error::other("nonfinite number"));
        }
        (5, value.to_bits().to_be_bytes())
    };
    output.write_all(&[tag])?;
    output.write_all(&bytes)
}

struct HashWriter {
    hash: Sha256,
    bytes: usize,
    exceeded: bool,
}

impl Write for HashWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() > MAX_FRAME_BYTES.saturating_sub(self.bytes) {
            self.exceeded = true;
            return Err(io::Error::other("intent byte limit"));
        }
        self.bytes += buffer.len();
        self.hash.update(buffer);
        Ok(buffer.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
