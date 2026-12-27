use async_trait::async_trait;
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
};
use turn::{
    auth::LongTermAuthHandler,
    relay::{RelayAddressGenerator, relay_range::RelayAddressGeneratorRanges},
    server::{
        Server,
        config::{ConnConfig, ServerConfig},
    },
};
use webrtc_util::{Conn, Result, vnet::net::Net};
type Socket = Arc<dyn Conn + Send + Sync>;
struct Range(RelayAddressGeneratorRanges);
struct PublicOnly(Socket, Ipv4Addr);

fn permitted(target: SocketAddr, public: Ipv4Addr) -> bool {
    let SocketAddr::V4(v) = target else {
        return false;
    };
    let ip = *v.ip();
    if ip == public {
        return (49160..=49223).contains(&v.port());
    }
    let [a, b, ..] = ip.octets();
    v.port() >= 1024
        && a > 0
        && a < 224
        && !ip.is_loopback()
        && !ip.is_private()
        && !ip.is_link_local()
        && !ip.is_documentation()
        && !(a == 100 && (64..128).contains(&b))
        && !(a == 198 && (b == 18 || b == 19))
        && !(a == 192 && b == 0)
}
#[async_trait]
impl RelayAddressGenerator for Range {
    fn validate(&self) -> std::result::Result<(), turn::Error> {
        self.0.validate()
    }
    fn supports_family(&self, ipv4: bool) -> bool {
        ipv4
    }
    async fn allocate_conn(
        &self,
        v: bool,
        port: u16,
    ) -> std::result::Result<(Socket, SocketAddr), turn::Error> {
        let (socket, addr) = self.0.allocate_conn(v, port).await?;
        let SocketAddr::V4(ip) = addr else {
            return Err(turn::Error::Other("IPv4 requise".into()));
        };
        Ok((Arc::new(PublicOnly(socket, *ip.ip())), addr))
    }
}
#[async_trait]
impl Conn for PublicOnly {
    async fn send_to(&self, b: &[u8], a: SocketAddr) -> Result<usize> {
        if permitted(a, self.1) {
            self.0.send_to(b, a).await
        } else {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into())
        }
    }
    async fn recv_from(&self, b: &mut [u8]) -> Result<(usize, SocketAddr)> {
        self.0.recv_from(b).await
    }
    async fn connect(&self, _: SocketAddr) -> Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into())
    }
    async fn recv(&self, b: &mut [u8]) -> Result<usize> {
        self.0.recv(b).await
    }
    async fn send(&self, b: &[u8]) -> Result<usize> {
        self.0.send(b).await
    }
    fn local_addr(&self) -> Result<SocketAddr> {
        self.0.local_addr()
    }
    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }
    async fn close(&self) -> Result<()> {
        self.0.close().await
    }
    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}
pub async fn start(ip: Ipv4Addr, secret: String) -> anyhow::Result<Server> {
    let bind = if ip.is_loopback() {
        ip
    } else {
        Ipv4Addr::UNSPECIFIED
    };
    let socket = tokio::net::UdpSocket::bind((bind, 3478)).await?;
    Ok(Server::new(ServerConfig {
        conn_configs: vec![ConnConfig {
            conn: Arc::new(socket),
            relay_addr_generator: Box::new(Range(RelayAddressGeneratorRanges {
                relay_address: ip.into(),
                min_port: 49160,
                max_port: 49223,
                max_retries: 12,
                address: bind.to_string(),
                net: Arc::new(Net::new(None)),
            })),
        }],
        realm: "penelope".into(),
        auth_handler: Arc::new(LongTermAuthHandler::new(secret)),
        channel_bind_timeout: Default::default(),
        alloc_close_notify: None,
    })
    .await?)
}
#[test]
fn local_network_is_not_a_peer() {
    let public = "203.0.113.1".parse().unwrap();
    for a in [
        "127.0.0.1:8787",
        "169.254.169.254:8080",
        "10.1.1.1:6000",
        "203.0.113.1:3478",
        "[::1]:10001",
        "100.64.0.1:8888",
    ] {
        assert!(!permitted(a.parse().unwrap(), public))
    }
    assert!(permitted("203.0.113.1:49161".parse().unwrap(), public));
}
