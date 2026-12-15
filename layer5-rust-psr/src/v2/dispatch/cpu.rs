use super::{Dispatcher, StoreError};
use mfn_binary_protocol::v2::{decode_body, Request, Response};
use std::time::{Duration, Instant};

impl Dispatcher {
    /// The owned permit lives in the blocking task even if its caller disconnects.
    /// At most four layer CPU tasks run; waiting requests retain bounded frames
    /// within the independent sixteen-connection limit.
    pub(super) async fn blocking<T, F>(&self, deadline: Instant, work: F) -> anyhow::Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> anyhow::Result<T> + Send + 'static,
    {
        let permit = tokio::time::timeout_at(deadline.into(), self.cpu.clone().acquire_owned())
            .await
            .map_err(|_| StoreError::Deadline)??;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            if Instant::now() >= deadline {
                return Err(StoreError::Deadline.into());
            }
            work()
        })
        .await?
    }
}

impl Dispatcher {
    pub(crate) async fn decode_request(
        &self,
        body: Vec<u8>,
        received: Instant,
    ) -> anyhow::Result<Request> {
        self.blocking(received + Duration::from_secs(30), move || {
            Ok(decode_body(&body)?)
        })
        .await
    }
}

impl Dispatcher {
    pub(crate) async fn encode_response(&self, response: Response) -> anyhow::Result<Vec<u8>> {
        self.blocking(Instant::now() + Duration::from_secs(30), move || {
            super::response::encode(response)
        })
        .await
    }
}
