//! `internal.shape.observe` and `internal.shape.complete`: service-private,
//! never public capabilities. The envelope is validated as the public
//! operation of the same shape (`pool.delete`: a pool-scoped mutation;
//! `pool.get`: a pool-scoped read); the payload is decoded with unknown
//! fields refused.
use super::{mutation, response, Dispatcher};
use crate::v2::{
    shape::{CompleteRequest, ObserveRequest},
    StoreError,
};
use mfn_binary_protocol::v2::{Request, Response};
use mfn_core::v2::Durability;
use serde_json::json;
use std::{sync::Arc, time::Instant};

pub(crate) use crate::v2::shape::{COMPLETE, OBSERVE};

fn decode<T: serde::de::DeserializeOwned>(request: &Request, public: &str) -> anyhow::Result<T> {
    let mut sanitized = request.clone();
    sanitized.operation = public.into();
    sanitized.payload = json!({});
    sanitized.validate(5, mfn_core::current_timestamp())?;
    Ok(serde_json::from_value(request.payload.clone()).map_err(StoreError::from)?)
}

impl Dispatcher {
    pub(super) async fn shape(
        &self,
        request: Request,
        deadline: Instant,
    ) -> anyhow::Result<Response> {
        if request.operation == OBSERVE {
            return self.observe(request, deadline).await;
        }
        let store = Arc::clone(&self.store);
        let source = request.clone();
        let value = self
            .blocking(deadline, move || {
                let payload: CompleteRequest = decode(&source, "pool.get")?;
                let pool = source.pool_id.as_deref().ok_or(StoreError::InvalidRecord)?;
                let answer = store.complete_until(pool, &payload, deadline)?;
                response::value(&answer)
            })
            .await?;
        Ok(response::ok(&request.request_id, value))
    }
}

impl Dispatcher {
    async fn observe(&self, request: Request, deadline: Instant) -> anyhow::Result<Response> {
        let store = Arc::clone(&self.store);
        let source = request.clone();
        let receipt = self
            .blocking(deadline, move || {
                let payload: ObserveRequest = decode(&source, "pool.delete")?;
                let pool = source.pool_id.as_deref().ok_or(StoreError::InvalidRecord)?;
                let id = source.operation_id.ok_or(StoreError::InvalidRecord)?;
                Ok(store.admit_observe_until(pool, &payload, id, deadline)?)
            })
            .await?;
        if request.durability.unwrap_or_default() == Durability::Committed {
            let remaining = deadline.saturating_duration_since(Instant::now());
            return Ok(match self.store.await_commit(&receipt, remaining).await {
                Ok(committed) => mutation::mutation_response(&request, committed),
                Err(_) => mutation::unconfirmed(&request, receipt),
            });
        }
        Ok(mutation::mutation_response(&request, receipt))
    }
}
