//! Paired devices reaching the server from another network, over iroh. The
//! connection is the same WebSocket as on TCP, on one stream.
//!
//! The endpoint is only up while a device is paired or a pairing is waiting.
//! Both live in files of the data folder, so that `lim-server pair` and
//! `unpair` work on a running server.

use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use iroh::endpoint::{Connection, QuicTransportConfig, VarInt, presets};
use iroh::tls::CaTlsConfig;
use iroh::{Endpoint, EndpointAddr, SecretKey};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{Semaphore, watch};

use crate::{Inner, net, private_dir};

const ALPN: &[u8] = b"lim/1";
/// Connections that have not said who they are.
const STRANGERS: usize = 16;
const PAIRING: Duration = Duration::from_secs(10 * 60);
const KEY: &str = "remote.key";
const DEVICES: &str = "devices.json";
const PENDING: &str = "pairing.json";
const RELAY: &str = "remote.relay";

/// How far the endpoint reaches.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Reach {
    /// Through n0's public relays and address lookup.
    #[default]
    Anywhere,
    /// Direct addresses only, for tests.
    Local,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Device {
    /// The public key it connects with.
    pub id: String,
    pub name: String,
    /// Milliseconds since 1970.
    pub paired_at: i64,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    secret: String,
    /// Milliseconds since 1970.
    expires: i64,
}

/// What `lim-server pair` gives the device.
pub struct Invite {
    /// The server's public key.
    pub id: String,
    /// Works once, for [`PAIRING`].
    pub secret: String,
    /// A hint: the id alone is enough while address lookup works.
    pub relay: Option<String>,
}

impl Invite {
    pub fn link(&self) -> String {
        let mut link = format!("lim://pair?id={}&secret={}", self.id, self.secret);
        if let Some(relay) = &self.relay {
            link.push_str("&relay=");
            link.push_str(relay);
        }
        link
    }
}

fn now() -> i64 {
    crate::now().0
}

fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    // Renamed into place, so that a reader never sees half of it.
    let new = path.with_extension("new");
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&new)?
        .write_all(contents)?;
    std::fs::rename(new, path)
}

fn random() -> std::io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(bytes)
}

fn key(data_dir: &Path) -> std::io::Result<SecretKey> {
    private_dir(data_dir)?;
    let path = data_dir.join(KEY);
    if let Some(bytes) = std::fs::read(&path).ok().and_then(|b| b.try_into().ok()) {
        return Ok(SecretKey::from_bytes(&bytes));
    }
    let bytes = random()?;
    write_private(&path, &bytes)?;
    Ok(SecretKey::from_bytes(&bytes))
}

/// The paired devices.
pub fn devices(data_dir: &Path) -> Vec<Device> {
    std::fs::read(data_dir.join(DEVICES))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(data_dir: &Path, devices: &[Device]) -> std::io::Result<()> {
    write_private(
        &data_dir.join(DEVICES),
        &serde_json::to_vec_pretty(devices)?,
    )
}

/// Forgets the devices whose id starts with `id`; a running server drops
/// their connections. Returns them.
pub fn unpair(data_dir: &Path, id: &str) -> std::io::Result<Vec<Device>> {
    let (gone, kept): (Vec<_>, Vec<_>) = devices(data_dir)
        .into_iter()
        .partition(|d| !id.is_empty() && d.id.starts_with(id));
    save(data_dir, &kept)?;
    Ok(gone)
}

fn pending(data_dir: &Path) -> Option<Pending> {
    let bytes = std::fs::read(data_dir.join(PENDING)).ok()?;
    let pending: Pending = serde_json::from_slice(&bytes).ok()?;
    (pending.expires > now()).then_some(pending)
}

/// Opens a pairing, which makes a running server listen. Waits up to `wait`
/// for it to say which relay it is on.
pub fn invite(data_dir: &Path, wait: Duration) -> std::io::Result<Invite> {
    let id = key(data_dir)?.public().to_string();
    let secret: String = random()?.iter().map(|b| format!("{b:02x}")).collect();
    let expires = now() + PAIRING.as_millis() as i64;
    let waiting = Pending {
        secret: secret.clone(),
        expires,
    };
    write_private(&data_dir.join(PENDING), &serde_json::to_vec(&waiting)?)?;
    let started = std::time::Instant::now();
    let relay = loop {
        let relay = std::fs::read_to_string(data_dir.join(RELAY)).ok();
        if relay.is_some() || started.elapsed() >= wait {
            break relay;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    Ok(Invite { id, secret, relay })
}

/// Whether the device may connect: it is paired, or it brings the secret of
/// the pairing that is waiting, which pairs it.
pub(crate) fn admit(data_dir: &Path, id: &str, secret: &str, name: &str) -> bool {
    // One at a time, so that a secret pairs one device.
    static LOCK: Mutex<()> = Mutex::new(());
    let _lock = LOCK.lock().expect("not poisoned");
    let mut paired = devices(data_dir);
    if paired.iter().any(|d| d.id == id) {
        return true;
    }
    if !pending(data_dir).is_some_and(|p| net::same_token(&p.secret, secret)) {
        return false;
    }
    if std::fs::remove_file(data_dir.join(PENDING)).is_err() {
        return false;
    }
    paired.push(Device {
        id: id.to_owned(),
        name: name.chars().take(64).collect(),
        paired_at: now(),
    });
    save(data_dir, &paired).is_ok()
}

/// One stream of a connection, read and written as one.
struct Stream(tokio::io::Join<iroh::endpoint::RecvStream, iroh::endpoint::SendStream>);

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

async fn bind(data_dir: &Path, reach: Reach) -> Result<Endpoint, String> {
    let key = key(data_dir).map_err(|e| e.to_string())?;
    // A client opens one stream and no more.
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(1))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .build();
    let builder = match reach {
        // The system's roots, for a VPN that inspects TLS.
        Reach::Anywhere => Endpoint::builder(presets::N0).ca_tls_config(CaTlsConfig::system()),
        Reach::Local => Endpoint::builder(presets::Minimal),
    };
    builder
        .secret_key(key)
        .alpns(vec![ALPN.to_vec()])
        .transport_config(transport)
        .bind()
        .await
        .map_err(|e| e.to_string())
}

/// Where the endpoint is, for a test to dial.
pub(crate) type Address = Arc<Mutex<Option<EndpointAddr>>>;

/// Keeps the endpoint up while it is wanted.
pub(crate) async fn run(
    inner: Arc<Inner>,
    reach: Reach,
    address: Address,
    mut stopped: watch::Receiver<bool>,
) {
    let data_dir = inner.config.data_dir.clone();
    let _ = std::fs::remove_file(data_dir.join(RELAY));
    let strangers = Arc::new(Semaphore::new(STRANGERS));
    let mut endpoint: Option<Endpoint> = None;
    let mut connections: Vec<(String, Connection)> = Vec::new();
    let mut relay = None;
    let (connected, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        let incoming = async {
            match &endpoint {
                Some(endpoint) => endpoint.accept().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = stopped.wait_for(|s| *s) => break,
            Some(arrival) = arrivals.recv() => connections.push(arrival),
            incoming = incoming => {
                let Some(incoming) = incoming else {
                    endpoint = None;
                    continue;
                };
                let Ok(permit) = strangers.clone().try_acquire_owned() else {
                    incoming.refuse();
                    continue;
                };
                let inner = inner.clone();
                let connected = connected.clone();
                tokio::spawn(async move {
                    let accept = async {
                        let conn = incoming.await.map_err(|e| e.to_string())?;
                        let (send, recv) = conn.accept_bi().await.map_err(|e| e.to_string())?;
                        Ok::<_, String>((conn, Stream(tokio::io::join(recv, send))))
                    };
                    let Ok(Ok((conn, stream))) =
                        tokio::time::timeout(Duration::from_secs(10), accept).await
                    else {
                        return;
                    };
                    let id = conn.remote_id().to_string();
                    let _ = connected.send((id.clone(), conn.clone()));
                    let who = net::Who::Device {
                        id,
                        _permit: permit,
                    };
                    if let Err(e) = net::connection(inner, stream, who).await {
                        eprintln!("lim-server: {}: {e}", conn.remote_id().fmt_short());
                    }
                    // Lets what was written, such as a refusal, get there.
                    let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
                });
            }
            _ = tick.tick() => {
                let paired = devices(&data_dir);
                let waiting = pending(&data_dir).is_some();
                let wanted = waiting || !paired.is_empty();
                if wanted && endpoint.is_none() {
                    match bind(&data_dir, reach).await {
                        Ok(bound) => {
                            eprintln!("lim-server: paired devices can reach {}", bound.id());
                            endpoint = Some(bound);
                        }
                        Err(e) => eprintln!("lim-server: cannot listen for devices: {e}"),
                    }
                }
                if !wanted && let Some(up) = endpoint.take() {
                    up.close().await;
                }
                connections.retain(|(id, conn)| {
                    if conn.close_reason().is_some() {
                        return false;
                    }
                    // One that is pairing is not on the list yet.
                    let keep = waiting || paired.iter().any(|d| d.id == *id);
                    if !keep {
                        conn.close(VarInt::from_u32(1), b"unpaired");
                    }
                    keep
                });
                let at = endpoint.as_ref().map(|e| {
                    let mut at = e.addr();
                    if reach == Reach::Local {
                        at = EndpointAddr::new(e.id());
                        for socket in e.bound_sockets() {
                            if socket.is_ipv4() {
                                at = at.with_ip_addr(([127, 0, 0, 1], socket.port()).into());
                            }
                        }
                    }
                    at
                });
                let now_on = at
                    .as_ref()
                    .and_then(|a| a.relay_urls().next())
                    .map(ToString::to_string);
                if now_on != relay {
                    let path = data_dir.join(RELAY);
                    let _ = match &now_on {
                        Some(url) => write_private(&path, url.as_bytes()),
                        None => std::fs::remove_file(path),
                    };
                    relay = now_on;
                }
                *address.lock().expect("not poisoned") = at;
            }
        }
    }
    if let Some(endpoint) = endpoint {
        // Tells the devices now, so that they do not wait to notice.
        let _ = tokio::time::timeout(Duration::from_secs(2), endpoint.close()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_pairs_one_device() {
        let dir = tempfile::tempdir().unwrap();
        let invite = invite(dir.path(), Duration::ZERO).unwrap();
        assert!(!admit(dir.path(), "aaaa", "wrong", "phone"));
        assert!(admit(dir.path(), "aaaa", &invite.secret, "phone"));
        assert!(!admit(dir.path(), "bbbb", &invite.secret, "other"));
        // A paired device needs no secret.
        assert!(admit(dir.path(), "aaaa", "", "phone"));
        assert_eq!(unpair(dir.path(), "aa").unwrap().len(), 1);
        assert!(!admit(dir.path(), "aaaa", "", "phone"));
    }

    #[test]
    fn an_expired_pairing_admits_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let waiting = Pending {
            secret: "s".into(),
            expires: now() - 1,
        };
        let bytes = serde_json::to_vec(&waiting).unwrap();
        write_private(&dir.path().join(PENDING), &bytes).unwrap();
        assert!(!admit(dir.path(), "aaaa", "s", "phone"));
    }
}
