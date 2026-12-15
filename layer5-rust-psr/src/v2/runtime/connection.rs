use super::{directory, failure::Failure};
use crate::v2::Dispatcher;
use mfn_binary_protocol::v2::read_body_after_first_async;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::{watch, OwnedSemaphorePermit},
};

const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) async fn run(
    mut stream: UnixStream,
    dispatch: Arc<Dispatcher>,
    mut stop: watch::Receiver<bool>,
    _permit: OwnedSemaphorePermit,
) -> Result<(), Failure> {
    if stream.peer_cred().map_err(|_| Failure::Internal)?.uid() != directory::uid() {
        return Err(Failure::Peer);
    }
    loop {
        if *stop.borrow() {
            return Ok(());
        }
        let first = tokio::select! {
            biased;
            _ = stop.changed() => return Ok(()),
            result = tokio::time::timeout(IO_TIMEOUT, stream.read_u8()) => result.map_err(|_| Failure::Peer)?.map_err(Failure::io)?,
        };
        let received = Instant::now();
        exchange(&mut stream, &dispatch, first, received).await?;
    }
}

async fn exchange(
    stream: &mut UnixStream,
    dispatch: &Arc<Dispatcher>,
    first: u8,
    received: Instant,
) -> Result<(), Failure> {
    let body = tokio::time::timeout(IO_TIMEOUT, read_body_after_first_async(stream, first))
        .await
        .map_err(|_| Failure::Peer)?
        .map_err(Failure::protocol)?;
    let request = dispatch
        .decode_request(body, received)
        .await
        .map_err(Failure::decoding)?;
    peer_correlation(&request.request_id)?;
    let request_id = request.request_id.clone();
    let response = dispatch.handle(request, received).await;
    response
        .validate_for(&request_id)
        .map_err(|_| Failure::Internal)?;
    let bytes = dispatch
        .encode_response(response)
        .await
        .map_err(|_| Failure::Internal)?;
    tokio::time::timeout(IO_TIMEOUT, stream.write_all(&bytes))
        .await
        .map_err(|_| Failure::Peer)?
        .map_err(Failure::io)?;
    Ok(())
}

fn peer_correlation(request_id: &str) -> Result<(), Failure> {
    // Match the shared envelope grammar before dispatch: an unrespondable peer
    // ID must not turn response validation into an internal owner failure.
    let valid = !request_id.is_empty()
        && request_id.len() <= 128
        && request_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !valid {
        return Err(Failure::Peer);
    }
    Ok(())
}
