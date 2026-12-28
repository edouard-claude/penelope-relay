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
    identity: RwLock<Identity>,
    data: PathBuf,
    slots: Semaphore,
}

struct Identity {
    key: String,
    pending: Option<String>,
}

fn valid(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Access {
    fn load(data: PathBuf, registrar: String) -> anyhow::Result<Self> {
        anyhow::ensure!(valid(&registrar), "jeton d'administration invalide");
        let read = |name: &str| -> anyhow::Result<Option<String>> {
            match fs::read_to_string(data.join(name)) {
                Ok(key) if key.is_empty() || valid(&key) => Ok(Some(key)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                _ => anyhow::bail!("état d'association invalide"),
            }
        };
        let key = read("device")?.unwrap_or_default();
        let pending = read("device.pending")?;
        // Une intention persistée interdit de réactiver la clé précédente au redémarrage.
        sync_dir(&data).map_err(|_| anyhow::anyhow!("état d'association non confirmé"))?;
        Ok(Self {
            registrar,
            identity: RwLock::new(Identity { key, pending }),
            data,
            slots: Semaphore::new(3),
        })
    }

    /// Le volume appartient à une seule instance. Création exclusive, droits
    /// privés et renommage atomique sur le même système de fichiers.
    fn persist(&self, name: &str, body: &str) -> io::Result<()> {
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
            .and_then(|_| fs::rename(&staging, self.data.join(name)));
        if result.is_err() {
            let _ = fs::remove_file(staging);
        }
        result
    }
}

fn sync_dir(data: &std::path::Path) -> io::Result<()> {
    fs::File::open(data)?.sync_all()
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
    change(&access, body, sync_dir).await
}

async fn change(
    access: &Access,
    body: String,
    confirm: impl FnOnce(&std::path::Path) -> io::Result<()>,
) -> StatusCode {
    let mut current = access.identity.write().await;
    if let Some(wanted) = &current.pending {
        if !body.is_empty() && !bool::from(wanted.as_bytes().ct_eq(body.as_bytes())) {
            return UNAVAILABLE;
        }
    } else {
        if bool::from(current.key.as_bytes().ct_eq(body.as_bytes())) {
            return StatusCode::NO_CONTENT;
        }
        if !current.key.is_empty() && !body.is_empty() {
            return StatusCode::CONFLICT;
        }
    }
    // Synchroniser l'intention AVANT le renommage de device. Une panne peut
    // laisser l'ancienne entrée sur disque, jamais la rendre utilisable.
    if access.persist("device.pending", &body).is_err() {
        return UNAVAILABLE;
    }
    current.pending = Some(body.clone());
    if sync_dir(&access.data).is_err()
        || access.persist("device", &body).is_err()
        || confirm(&access.data).is_err()
        || fs::remove_file(access.data.join("device.pending")).is_err()
        || sync_dir(&access.data).is_err()
    {
        return UNAVAILABLE;
    }
    current.key = body;
    current.pending = None;
    StatusCode::NO_CONTENT
}
async fn handle(
    State(access): State<Arc<Access>>,
    headers: HeaderMap,
    body: String,
) -> Result<String, StatusCode> {
    let token = bearer(&headers);
    let current = access.identity.read().await;
    if current.pending.is_some() {
        return Err(UNAVAILABLE);
    }
    if token.len() != 64 || !bool::from(token.as_bytes().ct_eq(current.key.as_bytes())) {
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
        assert_eq!(dir.load().identity.read().await.key, first);
        assert_eq!(set(&access, "").await, StatusCode::NO_CONTENT);
        assert_eq!(set(&access, "").await, StatusCode::NO_CONTENT);
        assert_eq!(
            handle(State(access.clone()), auth(&first), String::new()).await,
            Err(StatusCode::UNAUTHORIZED)
        );
        assert_eq!(set(&access, &other).await, StatusCode::NO_CONTENT);
        assert_eq!(dir.load().identity.read().await.key, other);
    }
    #[tokio::test]
    async fn concurrent_registration_has_one_winner() {
        let dir = Fixture::new();
        let access = dir.load();
        let first = "b".repeat(64);
        let second = "c".repeat(64);
        let guard = access.identity.write().await;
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
        assert_eq!(dir.load().identity.read().await.key, winner);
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
        assert!(access.identity.read().await.key.is_empty());
        assert!(Access::load(dir.0.clone(), access.registrar.clone()).is_err());
        fs::remove_dir(&file).unwrap();
        fs::write(file, "invalid").unwrap();
        assert!(Access::load(dir.0.clone(), access.registrar.clone()).is_err());
    }

    #[tokio::test]
    async fn unconfirmed_changes_suspend_sync_across_restarts() {
        let dir = Fixture::new();
        let access = dir.load();
        let first = "b".repeat(64);
        let other = "c".repeat(64);
        let fail = |_: &std::path::Path| Err(io::Error::other("panne"));
        assert_eq!(change(&access, first.clone(), fail).await, UNAVAILABLE);
        assert_eq!(
            handle(State(access.clone()), auth(&first), String::new()).await,
            Err(UNAVAILABLE)
        );
        assert_eq!(set(&access, &other).await, UNAVAILABLE);
        let access = dir.load();
        assert_eq!(set(&access, &other).await, UNAVAILABLE);
        assert_eq!(set(&access, &first).await, StatusCode::NO_CONTENT);
        assert_eq!(change(&access, String::new(), fail).await, UNAVAILABLE);
        // Le renommage de device est perdu, l'intention durable subsiste.
        fs::write(dir.0.join("device"), &first).unwrap();
        let access = dir.load();
        assert_eq!(
            handle(State(access.clone()), auth(&first), String::new()).await,
            Err(UNAVAILABLE)
        );
        assert_eq!(set(&access, &first).await, UNAVAILABLE);
        assert_eq!(set(&access, "").await, StatusCode::NO_CONTENT);
        assert!(dir.load().identity.read().await.key.is_empty());
        assert_eq!(change(&access, other, fail).await, UNAVAILABLE);
        assert_eq!(set(&access, "").await, StatusCode::NO_CONTENT);
    }
}
