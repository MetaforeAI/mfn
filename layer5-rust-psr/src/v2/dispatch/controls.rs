use super::{response, Dispatcher};
use mfn_binary_protocol::v2::{Request, Response};
use mfn_core::v2::payload::Action;
use serde_json::json;
use std::{sync::Arc, time::Instant};

impl Dispatcher {
    pub(super) async fn control(
        &self,
        request: &Request,
        action: &Action,
        deadline: Instant,
    ) -> anyhow::Result<Option<Response>> {
        let result = match action {
            Action::OperationGet(query) => {
                return Ok(Some(
                    self.operation(request, query.operation_id, deadline)
                        .await?,
                ));
            }
            Action::PauseWrites(_) | Action::ResumeWrites(_) => {
                let paused = matches!(action, Action::PauseWrites(_));
                let store = Arc::clone(&self.store);
                self.blocking(deadline, move || {
                    if paused {
                        store.pause_writes_until(deadline)?;
                    } else {
                        store.resume_writes_until(deadline)?;
                    }
                    Ok(())
                })
                .await?;
                json!({"admission": if paused { "paused" } else { "resumed" }})
            }
            Action::Flush(_) => response::value(
                &self
                    .store
                    .flush(deadline.saturating_duration_since(Instant::now()))
                    .await?,
            )?,
            Action::Snapshot(_) | Action::CheckpointPin(_) | Action::CheckpointRelease(_) => self
                .checkpoint_control(action, deadline)
                .await?
                .ok_or_else(|| anyhow::anyhow!("selected checkpoint control"))?,
            _ => return Ok(None),
        };
        Ok(Some(response::ok(&request.request_id, result)))
    }
}

impl Dispatcher {
    async fn operation(
        &self,
        request: &Request,
        id: mfn_core::v2::OperationId,
        deadline: Instant,
    ) -> anyhow::Result<Response> {
        let store = Arc::clone(&self.store);
        let request_id = request.request_id.clone();
        self.blocking(deadline, move || {
            let receipt = store.journal.status_until(id, deadline)?;
            let state = match &receipt {
                Some(receipt) => serde_json::to_value(receipt.state)?,
                None if id.validate_at(mfn_core::current_timestamp())
                    == Err(mfn_core::v2::ContractError::ExpiredOperation) =>
                {
                    json!("expired")
                }
                None => json!("unknown"),
            };
            let mut response =
                response::ok(&request_id, json!({"operation_id": id, "state": state}));
            response.receipts = receipt.into_iter().collect();
            Ok(response)
        })
        .await
    }
}
