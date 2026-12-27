//! Contrôles communs au relais et à la passerelle.
#![forbid(unsafe_code)]
use axum::{extract::Request, middleware::Next, response::Response};
use std::sync::atomic::{AtomicU64, Ordering};

fn failure_status(status: u16) -> Option<&'static AtomicU64> {
    static UNAUTHORIZED: AtomicU64 = AtomicU64::new(0);
    static CONFLICT: AtomicU64 = AtomicU64::new(0);
    static BUSY: AtomicU64 = AtomicU64::new(0);
    static UNAVAILABLE: AtomicU64 = AtomicU64::new(0);
    match status {
        401 => Some(&UNAUTHORIZED),
        409 => Some(&CONFLICT),
        429 => Some(&BUSY),
        503 => Some(&UNAVAILABLE),
        _ => None,
    }
}

/// Un compteur par processus. Les paliers limitent le volume sous charge.
/// Ne jamais conserver la requête, le jeton, l'adresse ou le message d'erreur.
pub async fn count_failures(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    let status = response.status().as_u16();
    if let Some(counter) = failure_status(status) {
        let n = counter.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        if n.is_power_of_two() || n.is_multiple_of(1024) {
            eprintln!("http_status={status} total={n}");
        }
    }
    response
}

pub async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("réception de SIGTERM");
        tokio::select! {
            _=term.recv()=>{},
            _=tokio::signal::ctrl_c()=>{},
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

#[test]
fn only_monitored_statuses_have_counters() {
    for status in [401, 409, 429, 503] {
        assert!(failure_status(status).is_some())
    }
    for status in [101, 200, 204, 404] {
        assert!(failure_status(status).is_none())
    }
}
