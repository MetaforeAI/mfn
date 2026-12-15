//! Framing for both full saves and the owner header. Old variants' formats
//! are unchanged. Never allocate dimensions or matrix shapes from a row.
use super::super::codec::{Reader, Writer};
use super::super::MappingError;
use super::{Associative, Head, Mode};
use mfn_core::v2::MAX_VECTOR_DIMENSION;

pub(super) const PREFIX: usize = 8 + 2 + 4 + 8 + 8;
const VERSION: u16 = 1;
const LINEAR: &[u8; 8] = b"mfnl2lin";
const MLP: &[u8; 8] = b"mfnl2mlp";

pub(super) fn frame(state: &Associative, inner: &[u8]) -> Vec<u8> {
    let magic = if state.mode == Mode::Linear {
        LINEAR
    } else {
        MLP
    };
    let mut writer = Writer::new(magic, VERSION);
    writer.u32(state.dimensions as u32);
    writer.u64(state.seed);
    writer.len(inner.len());
    let mut bytes = writer.finish();
    bytes.extend(inner);
    bytes
}

pub(super) struct Frame<'a> {
    pub mode: Mode,
    pub dimensions: usize,
    pub seed: u64,
    pub inner: &'a [u8],
    pub rest: &'a [u8],
}

pub(super) fn split(bytes: &[u8]) -> Result<Frame<'_>, MappingError> {
    let magic = bytes.get(..8).ok_or(MappingError::Truncated)?;
    let (mode, magic) = if magic == LINEAR {
        (Mode::Linear, LINEAR)
    } else if magic == MLP {
        (Mode::Mlp, MLP)
    } else {
        return Err(MappingError::BadMagic);
    };
    let mut reader = Reader::new(bytes, magic, VERSION)?;
    let dimensions = reader.u32()? as usize;
    if !(1..=MAX_VECTOR_DIMENSION).contains(&dimensions) {
        return Err(MappingError::Corrupt("associative dimensions"));
    }
    let seed = reader.u64()?;
    let len = reader.len(1)?;
    let (inner, rest) = bytes[PREFIX..].split_at(len);
    Ok(Frame {
        mode,
        dimensions,
        seed,
        inner,
        rest,
    })
}

pub(super) fn header(bytes: &[u8]) -> Result<Frame<'_>, MappingError> {
    let frame = split(bytes)?;
    if !frame.rest.is_empty() {
        return Err(MappingError::Corrupt("trailing header"));
    }
    Ok(frame)
}

impl Head {
    pub(super) fn data_len(&self) -> usize {
        8 + 4 * (self.mean.len() + self.first.len() + self.output.len())
    }

    pub(super) fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.data_len());
        bytes.extend(self.updates.to_le_bytes());
        for v in self.mean.iter().chain(&self.first).chain(&self.output) {
            bytes.extend(v.to_le_bytes());
        }
        bytes
    }

    pub(super) fn install(&mut self, bytes: &[u8]) -> Result<(), MappingError> {
        if bytes.len() != self.data_len() {
            return Err(MappingError::Corrupt("head length"));
        }
        let mut reader = Reader::plain(bytes);
        self.updates = reader.u64()?;
        for values in [&mut self.mean, &mut self.first, &mut self.output] {
            for value in values {
                *value = reader.f32()?;
                if value.abs() > 2.0 {
                    return Err(MappingError::Corrupt("head weight"));
                }
            }
        }
        reader.finish()
    }
}
