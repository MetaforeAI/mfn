mod checkpoints;
mod controls;
mod cpu;
mod experience;
mod failure;
mod internal;
mod mutation;
mod reads;
mod response;

use super::{CpeStore, StoreError};
use mfn_binary_protocol::v2::{Request, Response};
use mfn_core::v2::ContractError;
use std::{sync::Arc, time::Instant};
use tokio::sync::Semaphore;

/// The registry operations this layer serves; every other one is refused as
/// unsupported, whatever the registry lists.
pub(super) const SERVED: [&str; 15] = [
    "ping",
    "health.get",
    "stats.get",
    "pool.put",
    "pool.get",
    "pool.list",
    "pool.delete",
    "memory.delete",
    "operation.get",
    "admin.pause_writes",
    "admin.resume_writes",
    "admin.flush",
    "admin.snapshot",
    "admin.checkpoint.pin",
    "admin.checkpoint.release",
];

/// The service-private operations, never public registry capabilities.
pub(super) const INTERNAL: [&str; 5] = [
    "internal.experience.observe",
    "internal.context.activate",
    "internal.context.path",
    "internal.context.inspect",
    "internal.context.forget",
];

pub struct Dispatcher {
    pub(super) store: Arc<CpeStore>,
    cpu: Arc<Semaphore>,
}

impl Dispatcher {
    pub fn new(store: Arc<CpeStore>) -> Self {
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
        if matches!(
            request.operation.as_str(),
            "internal.context.inspect"
                | "internal.context.forget"
                | "internal.context.activate"
                | "internal.context.path"
        ) {
            return self.internal_context(request, deadline).await;
        }
        if request.operation == experience::OPERATION {
            return self.experience(request, deadline).await;
        }
        if !SERVED.contains(&request.operation.as_str()) {
            mfn_core::v2::Operation::lookup(&request.operation)?;
            return Err(ContractError::UnsupportedOperation.into());
        }
        let (request, action) = self
            .blocking(deadline, move || {
                let action = request.decode_action(4, mfn_core::current_timestamp())?;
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
