use super::{response, Dispatcher};
use mfn_core::v2::payload::Action;
use serde_json::{json, Value};
use std::{sync::Arc, time::Instant};

impl Dispatcher {
    pub(super) async fn checkpoint_control(
        &self,
        action: &Action,
        deadline: Instant,
    ) -> anyhow::Result<Option<Value>> {
        if !matches!(
            action,
            Action::Snapshot(_) | Action::CheckpointPin(_) | Action::CheckpointRelease(_)
        ) {
            return Ok(None);
        }
        let action = action.clone();
        let store = Arc::clone(&self.store);
        let result = self
            .blocking(deadline, move || match action {
                Action::Snapshot(_) => response::value(&store.checkpoint_until(deadline)?),
                Action::CheckpointPin(reference) => {
                    response::value(&store.pin_checkpoint_until(reference.lease_id, deadline)?)
                }
                Action::CheckpointRelease(reference) => {
                    store.release_checkpoint_until(reference.lease_id, deadline)?;
                    Ok(json!({"lease_id": reference.lease_id, "released": true}))
                }
                _ => unreachable!("checkpoint control selected"),
            })
            .await?;
        Ok(Some(result))
    }
}
