use super::{reads::required, response, Dispatcher};
use mfn_binary_protocol::v2::{Request, Response, Status, WireError};
use mfn_core::v2::{payload::Action, Durability, Receipt, ReceiptState};
use serde_json::json;
use std::{sync::Arc, time::Instant};

impl Dispatcher {
    pub(super) async fn mutate(
        &self,
        request: &Request,
        action: Action,
        deadline: Instant,
    ) -> anyhow::Result<Response> {
        let pool = required(request.pool_id.as_deref())?.to_owned();
        let id = request
            .operation_id
            .ok_or_else(|| anyhow::anyhow!("missing validated ID"))?;
        let store = Arc::clone(&self.store);
        let receipt = self
            .blocking(deadline, move || {
                if Instant::now() >= deadline {
                    return Err(super::super::StoreError::Deadline.into());
                }
                store
                    .admit_action_until(&pool, action, id, deadline)
                    .map_err(anyhow::Error::from)
            })
            .await?;
        let receipt = if request.durability.unwrap_or_default() == Durability::Committed {
            match self
                .store
                .await_commit(&receipt, deadline.saturating_duration_since(Instant::now()))
                .await
            {
                Ok(committed) => committed,
                Err(_) => return Ok(unconfirmed(request, receipt)),
            }
        } else {
            receipt
        };
        Ok(mutation_response(request, receipt))
    }
}

pub(super) fn unconfirmed(request: &Request, receipt: Receipt) -> Response {
    Response {
        version: 2,
        request_id: request.request_id.clone(),
        status: Status::Error,
        result: None,
        receipts: vec![receipt],
        error: Some(WireError {
            code: "durability_unconfirmed".into(),
            message: "Inspect operation receipt before retrying".into(),
            retryable: false,
        }),
    }
}

pub(super) fn mutation_response(request: &Request, receipt: Receipt) -> Response {
    let status = match receipt.state {
        ReceiptState::Committed => Status::Committed,
        ReceiptState::Accepted if request.durability == Some(Durability::Accepted) => {
            Status::Accepted
        }
        ReceiptState::Accepted => Status::Pending,
        _ => Status::Error,
    };
    let mut result = response::ok(
        &request.request_id,
        json!({
            "operation": request.operation, "pool_id": request.pool_id,
            "operation_id": receipt.operation_id,
        }),
    );
    result.status = status;
    let failed = receipt.state == ReceiptState::Failed;
    result.receipts.push(receipt);
    if status == Status::Error {
        result.result = None;
        result.error = Some(WireError {
            code: if failed {
                "durability_failed"
            } else {
                "durability_unconfirmed"
            }
            .into(),
            message: "Commit could not be confirmed; inspect receipt".into(),
            retryable: false,
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_confirmation_is_not_mislabeled_as_a_failed_write() {
        let request: Request = serde_json::from_value(json!({
            "version": 2, "request_id": "receipt-test", "operation": "memory.put", "pool_id": "a", "payload": {}
        })).unwrap();
        for (state, expected) in [
            (ReceiptState::Unknown, "durability_unconfirmed"),
            (ReceiptState::Expired, "durability_unconfirmed"),
            (ReceiptState::Failed, "durability_failed"),
        ] {
            let receipt = Receipt {
                store_generation: uuid::Uuid::new_v4(),
                writer_epoch: uuid::Uuid::new_v4(),
                sequence: 1,
                operation_id: mfn_core::v2::OperationId::new(),
                state,
            };
            let response = mutation_response(&request, receipt.clone());
            assert_eq!(response.status, Status::Error);
            assert_eq!(response.error.unwrap().code, expected);
            assert_eq!(response.receipts, vec![receipt]);
        }
    }
}
