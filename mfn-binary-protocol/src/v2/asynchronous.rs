use super::{
    encode_frame,
    frame::{decode_body, validate_length},
    Result,
};
use serde::{de::DeserializeOwned, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub async fn read_frame_async<R: AsyncRead + Unpin, T: DeserializeOwned>(
    reader: &mut R,
) -> Result<T> {
    let first = reader.read_u8().await?;
    decode_body(&read_body_after_first_async(reader, first).await?)
}

/// The caller can start its request clock at the first byte, independently of
/// the connection idle budget. Returns bounded bytes for off-thread decoding.
pub async fn read_body_after_first_async<R: AsyncRead + Unpin>(
    reader: &mut R,
    first: u8,
) -> Result<Vec<u8>> {
    let mut prefix = [first, 0, 0, 0];
    reader.read_exact(&mut prefix[1..]).await?;
    let length = u32::from_le_bytes(prefix) as usize;
    validate_length(length)?;
    let mut body = vec![0_u8; length];
    reader.read_exact(&mut body).await?;
    Ok(body)
}

pub async fn write_frame_async<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<()> {
    writer.write_all(&encode_frame(value)?).await?;
    Ok(())
}
