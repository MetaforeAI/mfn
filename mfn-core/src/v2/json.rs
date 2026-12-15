use super::{strict_json::check_frame, ContractError, Result, MAX_FRAME_BYTES};
use serde::Serialize;
use std::io::{self, Write};

/// A frame body, as every writer of a frame must produce it: serialized within
/// `MAX_FRAME_BYTES`, then checked by the strict reader's own parse, so nothing
/// is written that the reader would refuse. Past any bound: `PayloadTooLarge`.
pub fn frame_json<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let body = bounded_json(value, MAX_FRAME_BYTES)?;
    check_frame(&body)?;
    Ok(body)
}

/// Bound allocation while serializing, not after constructing an arbitrary Vec.
pub fn bounded_json<T: Serialize>(value: &T, max_bytes: usize) -> Result<Vec<u8>> {
    let mut writer = BoundedWriter {
        bytes: Vec::new(),
        max_bytes,
        exceeded: false,
    };
    let serialized = serde_json::to_writer(&mut writer, value);
    if writer.exceeded {
        return Err(ContractError::PayloadTooLarge);
    }
    serialized.map_err(|_| ContractError::Serialization)?;
    Ok(writer.bytes)
}

struct BoundedWriter {
    bytes: Vec<u8>,
    max_bytes: usize,
    exceeded: bool,
}

impl Write for BoundedWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() > self.max_bytes.saturating_sub(self.bytes.len()) {
            self.exceeded = true;
            return Err(io::Error::other("JSON byte budget exceeded"));
        }
        let required = self.bytes.len() + buffer.len();
        if required > self.bytes.capacity() {
            let capacity = required
                .max(self.bytes.capacity().saturating_mul(2))
                .min(self.max_bytes);
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(io::Error::other)?;
        }
        self.bytes.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
