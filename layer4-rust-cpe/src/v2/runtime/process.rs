use super::NativeServer;
use mfn_core::v2::RuntimeConfig;
use std::time::Duration;
use tokio::signal::unix::{signal, SignalKind};

/// Do not allow Runtime::drop to defeat the owner's absolute failed-drain bound.
/// Four request CPU permits plus one snapshot and one shutdown worker are bounded.
pub fn run_native() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .max_blocking_threads(6)
        .build()?;
    let result = runtime.block_on(run());
    runtime.shutdown_timeout(Duration::ZERO);
    result
}

async fn run() -> anyhow::Result<()> {
    let config = RuntimeConfig::from_env()?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let server = NativeServer::bind(&config)?;
    eprintln!("CPE protocol v2 listening; release qualification pending");
    server
        .serve(async move {
            tokio::select! {
                _ = interrupt.recv() => {},
                _ = terminate.recv() => {},
            }
        })
        .await
}
