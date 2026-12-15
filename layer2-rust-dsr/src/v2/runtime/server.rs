use super::{connection, directory, failure::Failure, listener::OwnedListener, token};
use crate::v2::{Dispatcher, DsrStore, StoreConfig};
use mfn_core::v2::RuntimeConfig;
use std::{
    future::Future,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{watch, Semaphore},
    task::JoinSet,
};

/// This staged adapter does not imply full v2 layer qualification. In particular,
/// health reports false readiness until the remaining qualification gates pass.
pub struct NativeServer {
    listener: OwnedListener,
    pub(super) store: Arc<DsrStore>,
    dispatch: Arc<Dispatcher>,
}

/// The store's settings from the runtime's: the engine root and both mapping settings.
pub(super) fn store_config(config: &RuntimeConfig) -> StoreConfig {
    StoreConfig {
        engine_root: Some(config.data_dir.clone()),
        mapping: config.dsr_mapping,
        mapping_mismatch: config.dsr_mapping_mismatch,
        ..StoreConfig::default()
    }
}

impl NativeServer {
    /// Blocking startup/recovery. Call before accepting requests.
    pub fn bind(config: &RuntimeConfig) -> anyhow::Result<Self> {
        directory::private(&config.data_dir)?;
        directory::private(&config.runtime_dir)?;
        token::validate(&config.auth_token_file)?;
        let listener = OwnedListener::bind(&config.layer_socket_path(2)?)?;
        let (store, _) = DsrStore::open(&config.layer_data_dir(2)?, store_config(config))?;
        let store = Arc::new(store);
        let dispatch = Arc::new(Dispatcher::new(Arc::clone(&store)));
        Ok(Self {
            listener,
            store,
            dispatch,
        })
    }

    pub async fn serve(self, stop: impl Future<Output = ()>) -> anyhow::Result<()> {
        let (signal, receiver) = watch::channel(false);
        let snapshots = super::snapshots::start(Arc::clone(&self.store), receiver.clone());
        self.serve_with(stop, signal, receiver, snapshots).await
    }
}

impl NativeServer {
    pub(super) async fn serve_with(
        self,
        stop: impl Future<Output = ()>,
        signal: watch::Sender<bool>,
        receiver: watch::Receiver<bool>,
        mut snapshots: tokio::task::JoinHandle<anyhow::Result<()>>,
    ) -> anyhow::Result<()> {
        let mut tasks = JoinSet::new();
        let (result, ended) = tokio::select! {
            biased;
            result = self.accept(stop, &mut tasks, receiver) => (result, false),
            _ = &mut snapshots => {
                self.store.snapshot_scheduler_failed();
                (Err(anyhow::anyhow!("Snapshot scheduler terminated unexpectedly")), true)
            }
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        let pause = self.store.pause_writes();
        let _ = signal.send(true);
        let drain = drain(&mut tasks, deadline).await;
        let snapshot_stop = if ended {
            Ok(())
        } else {
            super::snapshots::join(snapshots, deadline).await
        };
        drop(self.dispatch);
        let shutdown = shutdown(self.store, deadline).await;
        // The socket lease remains owned until all teardown attempts finish.
        drop(self.listener);
        result?;
        pause?;
        drain?;
        snapshot_stop?;
        shutdown
    }
}

impl NativeServer {
    async fn accept(
        &self,
        stop: impl Future<Output = ()>,
        tasks: &mut JoinSet<anyhow::Result<()>>,
        receiver: watch::Receiver<bool>,
    ) -> anyhow::Result<()> {
        let permits = Arc::new(Semaphore::new(16));
        tokio::pin!(stop);
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => return Ok(()),
                result = tasks.join_next(), if !tasks.is_empty() => { result.transpose()?.transpose()?; }
                accepted = self.listener.listener.accept() => {
                    let (stream, _) = accepted?;
                    let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else { continue; };
                    let dispatch = Arc::clone(&self.dispatch);
                    let stop = receiver.clone();
                    let store = Arc::clone(&self.store);
                    tasks.spawn(async move {
                        match connection::run(stream, dispatch, stop, permit).await {
                            Ok(()) => Ok(()),
                            Err(Failure::Peer) => { store.connection_failed(false); Ok(()) },
                            Err(Failure::Internal) => { store.connection_failed(true); Err(Failure::Internal.into()) },
                        }
                    });
                }
            }
        }
    }
}

async fn drain(tasks: &mut JoinSet<anyhow::Result<()>>, deadline: Instant) -> anyhow::Result<()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let result = tokio::time::timeout(remaining, async {
        let mut failure = None;
        while let Some(result) = tasks.join_next().await {
            let result = result
                .map_err(anyhow::Error::from)
                .and_then(std::convert::identity);
            if failure.is_none() {
                failure = result.err();
            }
        }
        failure.map_or(Ok::<(), anyhow::Error>(()), Err)
    })
    .await;
    match result {
        Ok(result) => result,
        Err(_) => {
            tasks.abort_all();
            anyhow::bail!("Connection drain deadline exceeded; shutdown not clean")
        }
    }
}

async fn shutdown(store: Arc<DsrStore>, deadline: Instant) -> anyhow::Result<()> {
    let mut store = Arc::try_unwrap(store)
        .map_err(|_| anyhow::anyhow!("Outstanding store references; shutdown not clean"))?;
    let timeout = deadline.saturating_duration_since(Instant::now());
    tokio::task::spawn_blocking(move || store.shutdown(timeout)).await??;
    Ok(())
}
