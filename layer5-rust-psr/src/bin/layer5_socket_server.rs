//! Native v2-only owner; global release qualification remains mandatory.
use layer5_psr::v2::NativeServer;
use mfn_core::v2::RuntimeConfig;
use std::time::Duration;
use tokio::signal::unix::{signal, SignalKind};

/// The contract's bounded runtime stop after the drain.
const RUNTIME_STOP: Duration = Duration::from_secs(1);

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(6)
        .enable_all()
        .build()?;
    let result = runtime.block_on(run());
    // A failed drain is already an error. The runtime gets a bounded one-second
    // stop: a kernel-stalled blocking worker cannot hold the process forever.
    runtime.shutdown_timeout(RUNTIME_STOP);
    result
}

async fn run() -> anyhow::Result<()> {
    let config = RuntimeConfig::from_env()?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let server = NativeServer::bind(&config)?;
    eprintln!(
        "PSR protocol v2 serving; operational health is live, release qualification is separate"
    );
    server
        .serve(async move {
            tokio::select! {
                _ = interrupt.recv() => {},
                _ = terminate.recv() => {},
            }
        })
        .await
}
