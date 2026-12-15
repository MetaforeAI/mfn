use super::{config, exchange, request, Running};
use crate::v2::{CpeStore, Dispatcher, StoreConfig};
use mfn_binary_protocol::v2::Status;
use serde_json::json;
use std::{
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};
use tokio::net::UnixStream;

#[tokio::test]
async fn connection_idle_time_does_not_consume_the_next_request_budget() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    let mut ping = request("ping", None, json!({}));
    ping.timeout_ms = Some(100);
    assert_eq!(exchange(&mut stream, &ping).await.status, Status::Ok);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(exchange(&mut stream, &ping).await.status, Status::Ok);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mutation_gate_contention_cannot_admit_after_deadline() {
    assert_lock_deadline(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn canonical_state_contention_cannot_admit_after_deadline() {
    assert_lock_deadline(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn read_lock_wait_respects_the_request_deadline() {
    let root = crate::v2::tests::directory();
    let store = Arc::new(
        CpeStore::open(root.path(), StoreConfig::default())
            .unwrap()
            .0,
    );
    let holder = hold_lock(Arc::clone(&store), true);
    let dispatch = Arc::new(Dispatcher::new(Arc::clone(&store)));
    let mut get = request("pool.get", Some("absent"), json!({}));
    get.timeout_ms = Some(20);
    let result = dispatch.handle(get, Instant::now()).await;
    assert_eq!(result.error.unwrap().code, "deadline");
    holder.join().unwrap();
    drop(dispatch);
    Arc::try_unwrap(store)
        .ok()
        .unwrap()
        .shutdown(Duration::from_secs(5))
        .unwrap();
}

#[tokio::test]
async fn invalid_maximum_timeout_cannot_overflow_the_request_clock() {
    let root = crate::v2::tests::directory();
    let config = config(root.path());
    let server = Running::start(&config);
    let mut stream = UnixStream::connect(config.layer_socket_path(4).unwrap())
        .await
        .unwrap();
    let mut ping = request("ping", None, json!({}));
    ping.timeout_ms = Some(u64::MAX);
    assert_eq!(
        exchange(&mut stream, &ping).await.error.unwrap().code,
        "invalid_request"
    );
    ping.timeout_ms = Some(100);
    assert_eq!(exchange(&mut stream, &ping).await.status, Status::Ok);
    server.stop().await;
}

async fn assert_lock_deadline(state_lock: bool) {
    let root = crate::v2::tests::directory();
    let store = Arc::new(
        CpeStore::open(root.path(), StoreConfig::default())
            .unwrap()
            .0,
    );
    let holder = hold_lock(Arc::clone(&store), state_lock);
    let dispatch = Arc::new(Dispatcher::new(Arc::clone(&store)));
    let mut put = request("pool.put", Some("too-late"), json!({"capacity": 1}));
    put.timeout_ms = Some(20);
    let id = put.operation_id.unwrap();
    let response = dispatch.handle(put, Instant::now()).await;
    holder.join().unwrap();
    assert!(
        response.receipts.is_empty(),
        "No late admission receipt allowed"
    );
    assert_eq!(response.error.unwrap().code, "deadline");
    assert!(store.journal.status(id).unwrap().is_none());
    assert_eq!(store.stats().pools, 0);
    drop(dispatch);
    Arc::try_unwrap(store)
        .ok()
        .unwrap()
        .shutdown(Duration::from_secs(5))
        .unwrap();
}

fn hold_lock(store: Arc<CpeStore>, state_lock: bool) -> std::thread::JoinHandle<()> {
    let (held, ready) = mpsc::sync_channel(0);
    let holder = std::thread::spawn(move || {
        if state_lock {
            let _lock = store.state.write();
            held.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(150));
        } else {
            let _lock = store.mutation.lock();
            held.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(150));
        }
    });
    ready.recv().unwrap();
    holder
}
