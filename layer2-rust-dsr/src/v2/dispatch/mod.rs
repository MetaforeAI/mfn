mod checkpoints;
mod controls;
mod cpu;
mod failure;
mod mapping;
mod mutation;
mod reads;
mod response;
#[cfg(test)]
mod tests;

use super::{DsrStore, StoreError};
use mfn_binary_protocol::v2::{Request, Response};
use std::{sync::Arc, time::Instant};
use tokio::sync::Semaphore;

pub struct Dispatcher {
    pub(super) store: Arc<DsrStore>,
    cpu: Arc<Semaphore>,
}

impl Dispatcher {
    pub fn new(store: Arc<DsrStore>) -> Self {
        Self {
            store,
            cpu: Arc::new(Semaphore::new(4)),
        }
    }

    /// Deadline starts at the first frame byte. An admitted mutation always returns
    /// its receipt, even when the remaining commit wait has expired.
    pub async fn handle(self: &Arc<Self>, request: Request, received: Instant) -> Response {
        let request_id = request.request_id.clone();
        let result = self.dispatch(request, received).await;
        match result {
            Ok(response) => response,
            Err(error) => failure::response(&request_id, error),
        }
    }
}

impl Dispatcher {
    async fn dispatch(
        self: &Arc<Self>,
        request: Request,
        received: Instant,
    ) -> anyhow::Result<Response> {
        let deadline = received + response::timeout(&request);
        if Instant::now() >= deadline {
            return Err(StoreError::Deadline.into());
        }
        if mapping::OPERATIONS.contains(&request.operation.as_str()) {
            return self.mapping(request, deadline).await;
        }
        let (request, action) = self
            .blocking(deadline, move || {
                let action = request.decode_action(2, mfn_core::current_timestamp())?;
                Ok((request, action))
            })
            .await?;
        if mfn_core::v2::Operation::lookup(&request.operation)?.mutation {
            return self.mutate(&request, action, deadline).await;
        }
        if let Some(response) = self.control(&request, &action, deadline).await? {
            return Ok(response);
        }
        let store = Arc::clone(&self.store);
        let pool = request.pool_id.clone();
        let value = self
            .blocking(deadline, move || {
                reads::execute(&store, pool.as_deref(), action, deadline)
            })
            .await?;
        Ok(response::ok(&request.request_id, value))
    }
}
