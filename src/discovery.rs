//! Автообнаружение в локальной сети.
//!
//! Каждый экземпляр программы раз в 2 секунды рассылает UDP-broadcast
//! со своим именем и TCP-портом. Все полученные объявления складываются
//! в общий реестр, который читает GUI.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use log::{debug, warn};
use serde::{Deserialize, Serialize};

/// UDP-порт обнаружения (общий для всех машин).
pub const DISCOVERY_PORT: u16 = 48621;
/// TCP-порт по умолчанию для стрима.
pub const DEFAULT_TCP_PORT: u16 = 48620;

const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(2);
const PEER_TTL: Duration = Duration::from_secs(9);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Announce {
    pub id: String,
    pub name: String,
    pub tcp_port: u16,
    pub version: u16,
}

#[derive(Debug, Clone)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub addr: SocketAddr,
    pub last_seen: Instant,
}

impl Peer {
    pub fn age(&self) -> Duration {
        self.last_seen.elapsed()
    }
}

pub type Registry = Arc<Mutex<HashMap<String, Peer>>>;

pub fn new_registry() -> Registry {
    Arc::new(Mutex::new(HashMap::new()))
}

/// Список пиров, отсортированный по имени (для GUI). Себя не показываем.
pub fn peers_except(reg: &Registry, my_id: &str) -> Vec<Peer> {
    let now = Instant::now();
    let mut out: Vec<Peer> = reg
        .lock()
        .unwrap()
        .values()
        .filter(|p| p.id != my_id && now.duration_since(p.last_seen) < PEER_TTL)
        .cloned()
        .collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

/// Запустить фоновые задачи обнаружения (анонс + приём + чистка).
pub fn spawn(reg: Registry, me: Announce) -> anyhow::Result<()> {
    let std_sock = make_socket(DISCOVERY_PORT)?;
    let udp = Arc::new(tokio::net::UdpSocket::from_std(std_sock)?);

    // Отправитель объявлений.
    {
        let udp = udp.clone();
        let me = me.clone();
        tokio::spawn(async move {
            let payload = match postcard::to_allocvec(&me) {
                Ok(p) => p,
                Err(e) => {
                    warn!("discovery: serialize failed: {e}");
                    return;
                }
            };
            let targets = [
                // Широковещательный адрес — работает в большинстве домашних сетей.
                SocketAddr::new(IpAddr::V4(Ipv4Addr::BROADCAST), DISCOVERY_PORT),
                // Loopback-broadcast: нужен, когда две копии запущены на одной машине.
                SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::new(127, 255, 255, 255)),
                    DISCOVERY_PORT,
                ),
            ];
            loop {
                for t in targets.iter() {
                    if let Err(e) = udp.send_to(&payload, t).await {
                        debug!("discovery: send to {t} failed: {e}");
                    }
                }
                tokio::time::sleep(ANNOUNCE_INTERVAL).await;
            }
        });
    }

    // Приёмник объявлений.
    {
        let udp = udp.clone();
        let reg = reg.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            loop {
                let (n, src) = match udp.recv_from(&mut buf).await {
                    Ok(v) => v,
                    Err(e) => {
                        warn!("discovery: recv failed: {e}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                };
                let Ok(a) = postcard::from_bytes::<Announce>(&buf[..n]) else {
                    continue;
                };
                if a.name.len() > 64
                    || a.name.chars().any(char::is_control)
                    || a.id.len() > 128
                    || a.tcp_port == 0
                    || a.version != crate::protocol::PROTO_VERSION
                {
                    continue;
                }
                let peer = Peer {
                    id: a.id.clone(),
                    name: if a.name.trim().is_empty() {
                        src.ip().to_string()
                    } else {
                        a.name
                    },
                    addr: SocketAddr::new(src.ip(), a.tcp_port),
                    last_seen: Instant::now(),
                };
                let mut r = reg.lock().unwrap();
                if r.len() < 128 || r.contains_key(&peer.id) {
                    r.insert(peer.id.clone(), peer);
                }
            }
        });
    }

    // Чистка «умерших» пиров.
    {
        let reg = reg.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let now = Instant::now();
                reg.lock()
                    .unwrap()
                    .retain(|_, p| now.duration_since(p.last_seen) < PEER_TTL);
            }
        });
    }

    Ok(())
}

fn make_socket(port: u16) -> anyhow::Result<std::net::UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let sock =
        Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).context("udp socket create")?;
    // REUSE нужен, чтобы на одной машине могли жить несколько экземпляров.
    sock.set_reuse_address(true).ok();
    sock.set_broadcast(true).context("set_broadcast")?;
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    sock.bind(&addr.into())
        .with_context(|| format!("bind udp :{port}"))?;
    sock.set_nonblocking(true)?;
    Ok(sock.into())
}

/// Свой собственный IPv4-адрес (для отображения в GUI).
pub fn local_ipv4() -> Option<Ipv4Addr> {
    // UDP-сокет без отправки: connect лишь выбирает маршрут и локальный адрес.
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:53").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(v4) if !v4.is_loopback() => Some(v4),
        _ => None,
    }
}
