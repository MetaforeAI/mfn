//! Service-private same-UID UDS operations, never public registry capabilities.
use super::{response, Dispatcher};
use crate::v2::{
    activation, activation::ContextActivate, path, ContextPath, CpeStore, ForgetEvidence,
    StoreError,
};
use mfn_binary_protocol::v2::{Request, Response};
use mfn_core::v2::payload::MemoryRef;
use serde_json::{json, Value};
use std::{sync::Arc, time::Instant};

impl Dispatcher {
    pub(super) async fn internal_context(
        &self,
        request: Request,
        deadline: Instant,
    ) -> anyhow::Result<Response> {
        let original = request.clone();
        let payload = self.blocking(deadline, move || validate(request)).await?;
        let pool = original
            .pool_id
            .as_deref()
            .ok_or(StoreError::InvalidRecord)?
            .to_owned();
        let store = Arc::clone(&self.store);
        let payload = match payload {
            Private::Read(read) => {
                let value = self
                    .blocking(deadline, move || read.answer(&store, &pool, deadline))
                    .await?;
                return Ok(response::ok(&original.request_id, value));
            }
            Private::Forget(payload) => payload,
        };
        let id = original.operation_id.ok_or(StoreError::InvalidRecord)?;
        let receipt = self
            .blocking(deadline, move || {
                Ok(store.admit_forget_evidence(&pool, payload, id, deadline)?)
            })
            .await?;
        Ok(self.confirm(&original, receipt, deadline).await)
    }
}

enum Private {
    Read(Read),
    Forget(ForgetEvidence),
}

enum Read {
    Inspect(MemoryRef),
    Activate(ContextActivate),
    Path(ContextPath),
}

impl Read {
    fn answer(self, store: &CpeStore, pool: &str, deadline: Instant) -> anyhow::Result<Value> {
        match self {
            Self::Inspect(reference) => {
                response::value(&store.inspect_evidence(pool, reference.memory_id, deadline)?)
            }
            Self::Activate(query) => response::value(&store.activate(pool, &query, deadline)?),
            Self::Path(query) => response::value(&store.path(pool, &query, deadline)?),
        }
    }
}

/// The envelope is checked as the public operation each private one mirrors: the
/// reads as `pool.get` (no operation ID or durability), forget as `memory.delete`.
fn validate(mut request: Request) -> anyhow::Result<Private> {
    let payload = request.payload.clone();
    let parsed = match request.operation.as_str() {
        "internal.context.inspect" => {
            Private::Read(Read::Inspect(serde_json::from_value(payload)?))
        }
        activation::OPERATION => Private::Read(Read::Activate(serde_json::from_value(payload)?)),
        path::OPERATION => Private::Read(Read::Path(serde_json::from_value(payload)?)),
        _ => forget(&mut request, payload)?,
    };
    if matches!(parsed, Private::Read(_)) {
        request.operation = "pool.get".into();
        request.payload = json!({});
    }
    request.decode_action(4, mfn_core::current_timestamp())?;
    Ok(parsed)
}

fn forget(request: &mut Request, payload: serde_json::Value) -> anyhow::Result<Private> {
    let payload: ForgetEvidence = serde_json::from_value(payload)?;
    payload.validate()?;
    request.operation = "memory.delete".into();
    request.payload = json!({"memory_id": payload.memory_id});
    Ok(Private::Forget(payload))
}
