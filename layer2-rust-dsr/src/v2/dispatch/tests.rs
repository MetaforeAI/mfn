use super::Dispatcher;
use crate::v2::{DsrStore, StoreConfig};
use mfn_binary_protocol::v2::{Request, Status};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[tokio::test]
async fn cpu_slot_wait_has_no_unbounded_blocking_queue_or_late_execution() {
    let root = crate::v2::tests::directory();
    let store = Arc::new(
        DsrStore::open(root.path(), StoreConfig::default())
            .unwrap()
            .0,
    );
    let dispatch = Arc::new(Dispatcher::new(Arc::clone(&store)));
    let busy = dispatch.cpu.clone().acquire_many_owned(4).await.unwrap();
    let request = Request {
        version: 2,
        request_id: "cpu-budget".into(),
        operation: "ping".into(),
        pool_id: None,
        payload: json!({}),
        timeout_ms: Some(10),
        operation_id: None,
        durability: None,
    };
    let result = dispatch.handle(request.clone(), Instant::now()).await;
    assert_eq!(result.error.unwrap().code, "deadline");
    drop(busy);
    assert_eq!(
        dispatch.handle(request, Instant::now()).await.status,
        Status::Ok
    );
    drop(dispatch);
    Arc::try_unwrap(store)
        .ok()
        .unwrap()
        .shutdown(Duration::from_secs(5))
        .unwrap();
}
