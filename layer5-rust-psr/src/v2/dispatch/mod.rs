mod checkpoints;
mod controls;
mod cpu;
mod failure;
mod mutation;
mod reads;
mod response;
mod shapes;

use super::{PsrStore, StoreError};
use mfn_binary_protocol::v2::{Request, Response};
use std::{sync::Arc, time::Instant};
use tokio::sync::Semaphore;

/// The registry operations layer 5 serves. Every other operation, the
/// retired `pattern.*` among them, is refused as unsupported.
pub(crate) const SERVED: [&str; 14] = [
    "ping",
    "health.get",
    "stats.get",
    "pool.put",
    "pool.get",
    "pool.list",
    "pool.delete",
    "operation.get",
    "admin.pause_writes",
    "admin.resume_writes",
    "admin.flush",
    "admin.snapshot",
    "admin.checkpoint.pin",
    "admin.checkpoint.release",
];

/// The service-private operations layer 5 serves.
pub(crate) const INTERNAL: [&str; 2] = [shapes::COMPLETE, shapes::OBSERVE];

pub struct Dispatcher {
    pub(super) store: Arc<PsrStore>,
    cpu: Arc<Semaphore>,
}

impl Dispatcher {
    pub fn new(store: Arc<PsrStore>) -> Self {
        Self {
            store,
            cpu: Arc::new(Semaphore::new(4)),
        }
    }
}

impl Dispatcher {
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
        match request.operation.as_str() {
            shapes::OBSERVE | shapes::COMPLETE => return self.shape(request, deadline).await,
            operation if !SERVED.contains(&operation) => {
                return Err(mfn_core::v2::ContractError::UnsupportedOperation.into())
            }
            _ => {}
        }
        let (request, action) = self
            .blocking(deadline, move || {
                let action = request.decode_action(5, mfn_core::current_timestamp())?;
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
