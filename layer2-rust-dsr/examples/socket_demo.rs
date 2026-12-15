//! Requires an actual v2 layer server. Missing/incompatible servers fail loudly.
use mfn_binary_protocol::v2::{read_frame_async, write_frame_async, Request, Response};
use tokio::net::UnixStream;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("usage: socket_demo SOCKET_PATH")?;
    let mut stream = UnixStream::connect(path).await?;
    let request = Request {
        version: 2,
        request_id: "socket-demo".into(),
        operation: "ping".into(),
        pool_id: None,
        payload: serde_json::json!({}),
        timeout_ms: Some(5000),
        operation_id: None,
        durability: None,
    };
    write_frame_async(&mut stream, &request).await?;
    let response: Response = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        read_frame_async(&mut stream),
    )
    .await??;
    response.validate_for(&request.request_id)?;
    println!("{:?}", response);
    Ok(())
}
