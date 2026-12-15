//! Native v2-only adapter. Snapshots/qualification still block full readiness.
use mfn_core::v2::RuntimeConfig;
use mfn_layer2_dsr::v2::NativeServer;
use tokio::signal::unix::{signal, SignalKind};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = RuntimeConfig::from_env()?;
    // Register before startup so a termination signal cannot be missed during
    // recovery. No process-wide socket or process cleanup is performed.
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let server = NativeServer::bind(&config)?;
    eprintln!("DSR protocol v2 serving; operational health and release qualification are separate");
    server
        .serve(async move {
            tokio::select! {
                _ = interrupt.recv() => {},
                _ = terminate.recv() => {},
            }
        })
        .await
}
