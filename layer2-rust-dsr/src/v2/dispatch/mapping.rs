//! Layer 2's private mapping operations, never public capabilities:
//! `internal.mapping.learn` and `internal.mapping.reset` (pool-scoped
//! mutations), `internal.mapping.activate` (pool-scoped read) and
//! `internal.mapping.warm` (non-journaled in-RAM startup warm-up).
use super::{mutation, response, Dispatcher};
use crate::v2::{ActivateRequest, DsrStore, LearnRequest, ResetRequest, StoreError, WarmRequest};
use mfn_binary_protocol::v2::{Request, Response};
use mfn_core::v2::{Durability, Receipt};
use serde_json::{json, Value};
use std::{sync::Arc, time::Instant};

pub(super) const LEARN: &str = "internal.mapping.learn";
pub(super) const ACTIVATE: &str = "internal.mapping.activate";
pub(super) const RESET: &str = "internal.mapping.reset";
pub(super) const WARM: &str = "internal.mapping.warm";

/// Every operation this module serves, as `health.get` lists them.
pub(super) const OPERATIONS: [&str; 4] = [LEARN, ACTIVATE, RESET, WARM];

/// Validates the envelope as the public operation with the same shape
/// (`pool.delete`: a pool-scoped mutation; `pool.get`: a pool-scoped read),
/// then decodes the payload with unknown fields refused.
fn decode<T: serde::de::DeserializeOwned>(request: &Request, public: &str) -> anyhow::Result<T> {
    let mut sanitized = request.clone();
    sanitized.operation = public.into();
    sanitized.payload = json!({});
    sanitized.validate(2, mfn_core::current_timestamp())?;
    let payload = serde_json::from_value(request.payload.clone()).map_err(StoreError::from)?;
    Ok(payload)
}

/// The pool a validated request names.
fn pool(request: &Request) -> anyhow::Result<&str> {
    Ok(request
        .pool_id
        .as_deref()
        .ok_or(StoreError::InvalidRecord)?)
}

impl Dispatcher {
    pub(super) async fn mapping(
        &self,
        request: Request,
        deadline: Instant,
    ) -> anyhow::Result<Response> {
        let admit: Admit = match request.operation.as_str() {
            LEARN => learn,
            RESET => reset,
            _ => return self.read_mapping(request, deadline).await,
        };
        self.mutate_mapping(request, deadline, admit).await
    }

    async fn read_mapping(&self, request: Request, deadline: Instant) -> anyhow::Result<Response> {
        let store = Arc::clone(&self.store);
        let source = request.clone();
        let value = self
            .blocking(deadline, move || read(&store, &source, deadline))
            .await?;
        Ok(response::ok(&request.request_id, value))
    }
}

/// Non-journaled pool-scoped mapping operations (`activate` and `warm`).
fn read(store: &DsrStore, source: &Request, deadline: Instant) -> anyhow::Result<Value> {
    let pool = pool(source)?;
    match source.operation.as_str() {
        ACTIVATE => {
            let payload: ActivateRequest = decode(source, "pool.get")?;
            response::value(&store.mapping_activate_until(pool, &payload, deadline)?)
        }
        WARM => {
            let payload: WarmRequest = decode(source, "pool.get")?;
            response::value(&store.mapping_warm_until(pool, &payload, deadline)?)
        }
        _ => Err(StoreError::InvalidRecord.into()),
    }
}

/// Admits a learn: decoded as a pool-scoped mutation.
fn learn(store: &DsrStore, source: &Request, deadline: Instant) -> anyhow::Result<Receipt> {
    let payload: LearnRequest = decode(source, "pool.delete")?;
    let id = source.operation_id.ok_or(StoreError::InvalidRecord)?;
    Ok(store.admit_mapping_learn_until(pool(source)?, &payload, id, deadline)?)
}

/// Admits a reset: decoded as a pool-scoped mutation.
fn reset(store: &DsrStore, source: &Request, deadline: Instant) -> anyhow::Result<Receipt> {
    let payload: ResetRequest = decode(source, "pool.delete")?;
    let id = source.operation_id.ok_or(StoreError::InvalidRecord)?;
    Ok(store.admit_mapping_reset_until(pool(source)?, &payload, id, deadline)?)
}

type Admit = fn(&DsrStore, &Request, Instant) -> anyhow::Result<Receipt>;

impl Dispatcher {
    /// A mapping mutation: admitted off the runtime, then awaited as any
    /// mutation is.
    async fn mutate_mapping(
        &self,
        request: Request,
        deadline: Instant,
        admit: Admit,
    ) -> anyhow::Result<Response> {
        let store = Arc::clone(&self.store);
        let source = request.clone();
        let receipt = self
            .blocking(deadline, move || admit(&store, &source, deadline))
            .await?;
        let receipt = if request.durability.unwrap_or_default() == Durability::Committed {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.store.await_commit(&receipt, remaining).await {
                Ok(committed) => committed,
                Err(_) => return Ok(mutation::unconfirmed(&request, receipt)),
            }
        } else {
            receipt
        };
        Ok(mutation::mutation_response(&request, receipt))
    }
}
