#![forbid(unsafe_code)]
mod hub;
mod media;
use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use hub::{Connection, Hub, Role};
use std::{
    env,
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::mpsc;

struct Relay {
    admin: String,
    secret: String,
    slots: Mutex<Hub<mpsc::Sender<Message>>>,
}

fn equal(a: &str, b: &str) -> bool {
    a.len() >= 32 && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}
fn header<'a>(h: &'a HeaderMap, k: &str) -> &'a str {
    h.get(k).and_then(|v| v.to_str().ok()).unwrap_or_default()
}
async fn upgrade(
    State(hub): State<Arc<Relay>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let bearer = header(&headers, "authorization")
        .strip_prefix("Bearer ")
        .unwrap_or("");
    let mac = equal(bearer, &hub.admin);
    let token = if mac {
        header(&headers, "x-phone")
    } else {
        bearer
    };
    if headers.contains_key("origin")
        || token.len() != 64
        || !token.bytes().all(|c| c.is_ascii_hexdigit())
        || (!mac && !hub.slots.lock().unwrap().accepts(token))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let token = token.to_owned();
    ws.max_message_size(65536)
        .max_frame_size(65536)
        .on_upgrade(move |socket| serve(hub, socket, mac, token))
}
async fn serve(hub: Arc<Relay>, mut socket: WebSocket, mac: bool, token: String) {
    let who = Connection {
        role: if mac { Role::Mac } else { Role::Phone },
        id: rand::random(),
    };
    let (send, mut rx) = mpsc::channel(16);
    let Ok((user, password)) =
        turn::auth::generate_long_term_credentials(&hub.secret, Duration::from_secs(3600))
    else {
        return;
    };
    let config = Message::Text(
        serde_json::json!({"user":user,"password":password})
            .to_string()
            .into(),
    );
    {
        let mut s = hub.slots.lock().unwrap();
        // Réserver les deux messages avant de remplacer le téléphone.
        let host = s.host().cloned();
        let mut notices = if !mac {
            let Some(host) = &host else { return };
            let Ok(slots) = host.try_reserve_many(2) else {
                return;
            };
            Some(slots)
        } else {
            None
        };
        if !s.connect(who, &token, send) {
            return;
        }
        if let Some(slots) = &mut notices {
            for (slot, msg) in slots.zip([config.clone(), Message::Text("join".into())]) {
                slot.send(msg);
            }
        }
    }
    // Premier envoi avant toute trame de signalisation. Même nettoyage en
    // cas d'échec d'écriture que pour une déconnexion ordinaire.
    let mut initial = Some(config);
    let mut tick = tokio::time::interval(Duration::from_secs(20));
    let mut alive = true;
    loop {
        let out = if let Some(config) = initial.take() {
            config
        } else {
            tokio::select! {
                _=tick.tick()=>{if !alive {break} alive=false;Message::Ping(vec![].into())},
                item=rx.recv()=>match item {Some(m)=>m,None=>break},
                item=socket.recv()=>match item {
                    Some(Ok(Message::Pong(_)))=>{alive=true;continue},
                    Some(Ok(Message::Ping(b)))=>Message::Pong(b),
                    Some(Ok(Message::Text(t))) if t.starts_with("v1.")=>{
                        let s=hub.slots.lock().unwrap();
                        let Ok(other)=s.route(who) else {break};
                        if let Some(send)=other && send.try_send(Message::Text(t)).is_err(){break}
                        continue
                    },
                    _=>break
                }
            }
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(8), socket.send(out)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
    if let Some(host) = hub.slots.lock().unwrap().disconnect(who) {
        let _ = host.try_send(Message::Text("left".into()));
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("off")).init();
    let admin = env::var("PENELOPE_ADMIN")?;
    anyhow::ensure!(
        admin.len() == 64 && admin.bytes().all(|x| x.is_ascii_hexdigit()),
        "PENELOPE_ADMIN doit contenir 64 caractères hexadécimaux"
    );
    let secret = format!(
        "{:064x}{:032x}",
        rand::random::<u128>(),
        rand::random::<u128>()
    );
    let _turn = media::start(env::var("PUBLIC_IPV4")?.parse()?, secret.clone()).await?;
    let hub = Arc::new(Relay {
        admin,
        secret,
        slots: Mutex::default(),
    });
    let app = Router::new()
        .route("/v1/signal", get(upgrade))
        .route("/health", get(|| async { "ok" }))
        .layer(axum::middleware::from_fn(penelope_relay::count_failures))
        .with_state(hub);
    axum::serve(tokio::net::TcpListener::bind("127.0.0.1:8787").await?, app)
        .with_graceful_shutdown(penelope_relay::shutdown())
        .await?;
    Ok(())
}
