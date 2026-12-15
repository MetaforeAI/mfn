use super::{ProtocolError, Result};
use mfn_core::v2::MAX_FRAME_BYTES;
use serde::{de::DeserializeOwned, Serialize};
use std::io::{Read, Write};

/// A frame as its receiver must be able to read it: within the byte bound and, by the
/// strict reader's own parse, within its depth, collection and node bounds too. A value
/// past any of them is refused here (`PayloadTooLarge`), not sent.
pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let body = mfn_core::v2::bounded_json(value, MAX_FRAME_BYTES)?;
    validate_length(body.len())?;
    mfn_core::v2::check_frame(&body)?;
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

pub fn decode_frame<T: DeserializeOwned>(frame: &[u8]) -> Result<T> {
    let prefix = frame
        .get(..4)
        .ok_or(ProtocolError::InvalidLength(frame.len()))?;
    let length = u32::from_le_bytes(prefix.try_into().unwrap()) as usize;
    validate_length(length)?;
    if frame.len() != length + 4 {
        return Err(ProtocolError::InvalidLength(frame.len()));
    }
    decode_body(&frame[4..])
}

pub fn read_frame<R: Read, T: DeserializeOwned>(reader: &mut R) -> Result<T> {
    let mut prefix = [0_u8; 4];
    reader.read_exact(&mut prefix)?;
    let length = u32::from_le_bytes(prefix) as usize;
    validate_length(length)?;
    let mut body = vec![0_u8; length];
    reader.read_exact(&mut body)?;
    decode_body(&body)
}

pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, value: &T) -> Result<()> {
    writer.write_all(&encode_frame(value)?)?;
    Ok(())
}

pub fn decode_body<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    validate_length(body.len())?;
    Ok(mfn_core::v2::strict_json(body)?)
}

pub(super) fn validate_length(length: usize) -> Result<()> {
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(ProtocolError::InvalidLength(length));
    }
    Ok(())
}
