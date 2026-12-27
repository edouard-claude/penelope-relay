#![forbid(unsafe_code)]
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
use std::{
    env,
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::mpsc;

struct Hub {
    admin: String,
    secret: String,
    slots: Mutex<Slots>,
}
struct Peer {
    id: u64,
    send: mpsc::Sender<Message>,
}
#[derive(Default)]
struct Slots {
    token: String,
    mac: Option<Peer>,
    phone: Option<Peer>,
}

fn equal(a: &str, b: &str) -> bool {
    a.len() >= 32 && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}
fn header<'a>(h: &'a HeaderMap, k: &str) -> &'a str {
    h.get(k).and_then(|v| v.to_str().ok()).unwrap_or_default()
}
async fn upgrade(
    State(hub): State<Arc<Hub>>,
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
        || (!mac && !equal(token, &hub.slots.lock().unwrap().token))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let token = token.to_owned();
    ws.max_message_size(65536)
        .max_frame_size(65536)
        .on_upgrade(move |socket| serve(hub, socket, mac, token))
}
async fn serve(hub: Arc<Hub>, mut socket: WebSocket, mac: bool, token: String) {
    let id = rand::random();
    let (send, mut rx) = mpsc::channel(16);
    let peer = Peer { id, send };
    let Ok((user, password)) =
        turn::auth::generate_long_term_credentials(&hub.secret, Duration::from_secs(3600))
    else {
        return;
    };
    let config = serde_json::json!({"user":user,"password":password});
    if socket
        .send(Message::Text(config.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    {
        let mut s = hub.slots.lock().unwrap();
        if mac {
            s.phone = None;
            s.token = token;
            s.mac = Some(peer);
        } else {
            if !equal(&s.token, &token) {
                return;
            }
            let Some(host) = s.mac.as_ref() else { return };
            if host
                .send
                .try_send(Message::Text(config.to_string().into()))
                .is_err()
                || host.send.try_send(Message::Text("join".into())).is_err()
            {
                return;
            }
            s.phone = Some(peer);
        }
    }
    let mut tick = tokio::time::interval(Duration::from_secs(20));
    let mut alive = true;
    loop {
        let out = tokio::select! {
            _=tick.tick()=>{if !alive {break} alive=false;Message::Ping(vec![].into())},
            item=rx.recv()=>match item {Some(m)=>m,None=>break},
            item=socket.recv()=>match item {
                Some(Ok(Message::Pong(_)))=>{alive=true;continue},
                Some(Ok(Message::Ping(b)))=>Message::Pong(b),
                Some(Ok(Message::Text(t))) if t.starts_with("v1.")=>{
                    let s=hub.slots.lock().unwrap();
                    let (me,other)=if mac {(&s.mac,&s.phone)}else{(&s.phone,&s.mac)};
                    if me.as_ref().map(|p|p.id)!=Some(id){break}
                    if let Some(p)=other && p.send.try_send(Message::Text(t)).is_err(){break}
                    continue
                },
                _=>break
            }
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(8), socket.send(out)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
    let mut s = hub.slots.lock().unwrap();
    if mac && s.mac.as_ref().map(|p| p.id) == Some(id) {
        *s = Slots::default()
    }
    if !mac && s.phone.as_ref().map(|p| p.id) == Some(id) {
        s.phone = None;
        if let Some(p) = &s.mac {
            let _ = p.send.try_send(Message::Text("left".into()));
        }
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
    let hub = Arc::new(Hub {
        admin,
        secret,
        slots: Mutex::default(),
    });
    let app = Router::new()
        .route("/v1/signal", get(upgrade))
        .route("/health", get(|| async { "ok" }))
        .with_state(hub);
    axum::serve(tokio::net::TcpListener::bind("127.0.0.1:8787").await?, app).await?;
    Ok(())
}
