//! Passerelle limitée à la projection compagnon, hors du processus TURN.
#![forbid(unsafe_code)]
use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use std::{process::Stdio, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::{io::AsyncWriteExt, process::Command, sync::Semaphore};
struct Access {
    registrar: String,
    key: std::sync::Mutex<String>,
    slots: Semaphore,
}
fn bearer(headers: &HeaderMap) -> &str {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .unwrap_or("")
}
async fn register(
    State(access): State<Arc<Access>>,
    headers: HeaderMap,
    body: String,
) -> StatusCode {
    if !bool::from(
        bearer(&headers)
            .as_bytes()
            .ct_eq(access.registrar.as_bytes()),
    ) {
        return StatusCode::UNAUTHORIZED;
    }
    if !body.is_empty() && (body.len() != 64 || !body.bytes().all(|b| b.is_ascii_hexdigit())) {
        return StatusCode::BAD_REQUEST;
    }
    let mut current = access.key.lock().unwrap();
    if *current != body {
        if std::fs::write("/data/device.new", &body)
            .and_then(|_| std::fs::rename("/data/device.new", "/data/device"))
            .is_err()
        {
            return StatusCode::SERVICE_UNAVAILABLE;
        }
        *current = body;
    }
    StatusCode::NO_CONTENT
}
async fn handle(
    State(access): State<Arc<Access>>,
    headers: HeaderMap,
    body: String,
) -> Result<String, StatusCode> {
    let token = bearer(&headers);
    if token.len() != 64
        || !bool::from(
            token
                .as_bytes()
                .ct_eq(access.key.lock().unwrap().as_bytes()),
        )
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let _permit = access
        .slots
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let err = StatusCode::SERVICE_UNAVAILABLE;
    let mut child = Command::new("/app/penelope-sync")
        .arg("surface")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| err)?;
    child
        .stdin
        .take()
        .ok_or(err)?
        .write_all(body.as_bytes())
        .await
        .map_err(|_| err)?;
    let output = tokio::time::timeout(Duration::from_secs(14), child.wait_with_output())
        .await
        .map_err(|_| err)?
        .map_err(|_| err)?;
    if !output.status.success() {
        return Err(err);
    }
    String::from_utf8(output.stdout).map_err(|_| err)
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let key = std::fs::read_to_string("/run/mobile")?.trim().to_owned();
    anyhow::ensure!(key.len() == 64);
    let app = Router::new()
        .route("/v1/sync", post(handle))
        .route("/v1/device", post(register))
        .layer(DefaultBodyLimit::max(65536))
        .with_state(Arc::new(Access {
            registrar: key,
            key: std::sync::Mutex::new(std::fs::read_to_string("/data/device").unwrap_or_default()),
            slots: Semaphore::new(3),
        }));
    axum::serve(tokio::net::TcpListener::bind("127.0.0.1:8790").await?, app).await?;
    Ok(())
}
