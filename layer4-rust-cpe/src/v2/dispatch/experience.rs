//! `internal.experience.observe`: one experience, admitted as one journal event under
//! the request's operation ID. A retry with the same payload returns the original
//! receipt and the same answer; with a different payload it is a conflict.
use super::{mutation, Dispatcher};
use crate::v2::{ExperienceObserve, StoreError};
use mfn_binary_protocol::v2::{Request, Response, Status};
use mfn_core::v2::Durability;
use serde_json::json;
use std::{sync::Arc, time::Instant};

pub(super) use crate::v2::experience::OPERATION;

impl Dispatcher {
    pub(super) async fn experience(
        &self,
        request: Request,
        deadline: Instant,
    ) -> anyhow::Result<Response> {
        let (request, observe) = self
            .blocking(deadline, move || {
                let observe: ExperienceObserve = serde_json::from_value(request.payload.clone())?;
                validate_envelope(&request, &observe)?;
                Ok((request, observe))
            })
            .await?;
        let pool = request.pool_id.clone().ok_or(StoreError::InvalidRecord)?;
        let id = request.operation_id.ok_or(StoreError::InvalidRecord)?;
        let applied = observe.transitions();
        let store = Arc::clone(&self.store);
        let receipt = self
            .blocking(deadline, move || {
                Ok(store.admit_experience(&pool, &observe, id, deadline)?)
            })
            .await?;
        let receipt = if request.durability == Some(Durability::Accepted) {
            receipt
        } else {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.store.await_commit(&receipt, remaining).await {
                Ok(committed) => committed,
                Err(_) => return Ok(mutation::unconfirmed(&request, receipt)),
            }
        };
        let sequence = receipt.sequence;
        let mut response = mutation::mutation_response(&request, receipt);
        if response.status != Status::Error {
            response.result =
                Some(json!({"applied": applied, "skipped": [], "sequence": sequence}));
        }
        Ok(response)
    }
}

/// The envelope is checked as the mutation it mirrors, `memory.delete`: a pool, an
/// original operation ID and the common fields.
fn validate_envelope(request: &Request, observe: &ExperienceObserve) -> anyhow::Result<()> {
    let mut mirror = request.clone();
    mirror.operation = "memory.delete".into();
    mirror.payload = json!({"memory_id": observe.arrived.first()});
    mirror.decode_action(4, mfn_core::current_timestamp())?;
    Ok(())
}
