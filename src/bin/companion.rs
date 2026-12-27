//! Passerelle limitée à la projection compagnon, hors du processus TURN.
#![forbid(unsafe_code)]
use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    sync::{RwLock, Semaphore},
};

const MAX_PACKET: usize = 98_304;
const UNAVAILABLE: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

struct Access {
    registrar: String,
    key: RwLock<String>,
    data: PathBuf,
    slots: Semaphore,
}

fn valid(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Access {
    fn load(data: PathBuf, registrar: String) -> anyhow::Result<Self> {
        anyhow::ensure!(valid(&registrar), "jeton d'administration invalide");
        let key = match fs::read_to_string(data.join("device")) {
            Ok(key) => key,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.into()),
        };
        anyhow::ensure!(key.is_empty() || valid(&key), "état d'association invalide");
        Ok(Self {
            registrar,
            key: RwLock::new(key),
            data,
            slots: Semaphore::new(3),
        })
    }

    /// Le volume appartient à une seule instance. Création exclusive, droits
    /// privés et renommage atomique sur le même système de fichiers.
    fn persist(&self, body: &str) -> io::Result<()> {
        let staging = self
            .data
            .join(format!(".device-{:032x}", rand::random::<u128>()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&staging)?;
        let result = file
            .write_all(body.as_bytes())
            .and_then(|_| file.sync_all())
            .and_then(|_| fs::rename(&staging, self.data.join("device")));
        if result.is_err() {
            let _ = fs::remove_file(staging);
        }
        result
    }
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
    if !body.is_empty() && !valid(&body) {
        return StatusCode::BAD_REQUEST;
    }
    // Sérialise l'enregistrement et la révocation avec les requêtes admises.
    let mut current = access.key.write().await;
    if !bool::from(current.as_bytes().ct_eq(body.as_bytes())) {
        if !current.is_empty() && !body.is_empty() {
            return StatusCode::CONFLICT;
        }
        if access.persist(&body).is_err() {
            return UNAVAILABLE;
        }
        *current = body;
    }
    #[cfg(unix)]
    if fs::File::open(&access.data)
        .and_then(|dir| dir.sync_all())
        .is_err()
    {
        return UNAVAILABLE;
    }
    StatusCode::NO_CONTENT
}
async fn handle(
    State(access): State<Arc<Access>>,
    headers: HeaderMap,
    body: String,
) -> Result<String, StatusCode> {
    let token = bearer(&headers);
    let current = access.key.read().await;
    if token.len() != 64 || !bool::from(token.as_bytes().ct_eq(current.as_bytes())) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let _permit = access
        .slots
        .try_acquire()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let result = tokio::time::timeout(Duration::from_secs(14), forward(&body)).await;
    drop(current);
    result.map_err(|_| UNAVAILABLE)?
}

async fn forward(body: &str) -> Result<String, StatusCode> {
    // Le moteur valide le contrat signé. Ne jamais re-sérialiser son enveloppe.
    let mut child = Command::new("/app/penelope-sync")
        .arg("surface")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    child
        .stdin
        .take()
        .ok_or(UNAVAILABLE)?
        .write_all(body.as_bytes())
        .await
        .map_err(|_| UNAVAILABLE)?;
    let output = child.wait_with_output().await.map_err(|_| UNAVAILABLE)?;
    if !output.status.success() {
        return Err(UNAVAILABLE);
    }
    String::from_utf8(output.stdout).map_err(|_| UNAVAILABLE)
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let key = fs::read_to_string("/run/mobile")?.trim().to_owned();
    let app = Router::new()
        .route("/v1/sync", post(handle))
        .route("/v1/device", post(register))
        .layer(DefaultBodyLimit::max(MAX_PACKET))
        .layer(axum::middleware::from_fn(penelope_relay::count_failures))
        .with_state(Arc::new(Access::load("/data".into(), key)?));
    axum::serve(tokio::net::TcpListener::bind("127.0.0.1:8790").await?, app)
        .with_graceful_shutdown(penelope_relay::shutdown())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let data = std::env::temp_dir()
                .join(format!("penelope-relay-{:032x}", rand::random::<u128>()));
            fs::create_dir(&data).unwrap();
            Self(data)
        }
        fn load(&self) -> Arc<Access> {
            Arc::new(Access::load(self.0.clone(), "a".repeat(64)).unwrap())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn auth(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("authorization", format!("Bearer {token}").parse().unwrap());
        h
    }
    async fn set(access: &Arc<Access>, key: &str) -> StatusCode {
        register(
            State(access.clone()),
            auth(&access.registrar),
            key.to_owned(),
        )
        .await
    }
    #[tokio::test]
    async fn new_identity_requires_explicit_revocation_even_after_restart() {
        let dir = Fixture::new();
        let original = dir.load();
        let first = "b".repeat(64);
        let other = "c".repeat(64);
        assert_eq!(set(&original, &first).await, StatusCode::NO_CONTENT);
        let access = dir.load();
        assert_eq!(set(&access, &first).await, StatusCode::NO_CONTENT);
        assert_eq!(set(&access, &other).await, StatusCode::CONFLICT);
        assert_eq!(
            register(State(access.clone()), auth(&first), String::new()).await,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(set(&access, "invalide").await, StatusCode::BAD_REQUEST);
        assert_eq!(*dir.load().key.read().await, first);
        assert_eq!(set(&access, "").await, StatusCode::NO_CONTENT);
        assert_eq!(set(&access, "").await, StatusCode::NO_CONTENT);
        assert_eq!(
            handle(State(access.clone()), auth(&first), String::new()).await,
            Err(StatusCode::UNAUTHORIZED)
        );
        assert_eq!(set(&access, &other).await, StatusCode::NO_CONTENT);
        assert_eq!(*dir.load().key.read().await, other);
    }
    #[tokio::test]
    async fn concurrent_registration_has_one_winner() {
        let dir = Fixture::new();
        let access = dir.load();
        let first = "b".repeat(64);
        let second = "c".repeat(64);
        let guard = access.key.write().await;
        let a = tokio::spawn(register(
            State(access.clone()),
            auth(&access.registrar),
            first.clone(),
        ));
        let b = tokio::spawn(register(
            State(access.clone()),
            auth(&access.registrar),
            second.clone(),
        ));
        tokio::task::yield_now().await;
        drop(guard);
        let (a, b) = tokio::join!(a, b);
        let winner = match (a.unwrap(), b.unwrap()) {
            (StatusCode::NO_CONTENT, StatusCode::CONFLICT) => first,
            (StatusCode::CONFLICT, StatusCode::NO_CONTENT) => second,
            _ => panic!("une seule inscription doit être acceptée"),
        };
        assert_eq!(*dir.load().key.read().await, winner);
        let _all = access.slots.acquire_many(3).await.unwrap();
        assert_eq!(
            handle(State(access.clone()), auth(&winner), String::new()).await,
            Err(StatusCode::TOO_MANY_REQUESTS)
        );
    }
    #[tokio::test]
    async fn invalid_storage_does_not_open_registration() {
        let dir = Fixture::new();
        let access = dir.load();
        let file = dir.0.join("device");
        fs::create_dir(&file).unwrap();
        assert_eq!(set(&access, &"b".repeat(64)).await, UNAVAILABLE);
        assert!(access.key.read().await.is_empty());
        assert!(Access::load(dir.0.clone(), access.registrar.clone()).is_err());
        fs::remove_dir(&file).unwrap();
        fs::write(file, "invalid").unwrap();
        assert!(Access::load(dir.0.clone(), access.registrar.clone()).is_err());
    }
}
