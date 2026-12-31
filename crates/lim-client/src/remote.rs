//! Dialling a server from another network, over iroh. The url is
//! `iroh://<server key>?relay=<url>`; the relay is a hint.

use std::pin::Pin;
use std::task::{Context, Poll};

use iroh::endpoint::{Connection, QuicTransportConfig, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const ALPN: &[u8] = b"lim/1";
pub(crate) const SCHEME: &str = "iroh://";

/// A new key for this device. It is paired by it, so keep it.
pub fn new_device_key() -> [u8; 32] {
    SecretKey::generate().to_bytes()
}

/// Lets iroh read the network's DNS servers, which it does through Java.
/// Only the first call counts.
///
/// # Safety
///
/// `vm` must be the process's `JavaVM` and `context` a global reference to its
/// application `Context`, both valid from now on.
#[cfg(target_os = "android")]
pub unsafe fn set_android_context(vm: *mut std::ffi::c_void, context: *mut std::ffi::c_void) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: the caller's.
    ONCE.call_once(|| unsafe { iroh::dns::install_android_jni_context(vm, context) });
}

/// Where a url points.
pub(crate) struct Target {
    address: EndpointAddr,
    /// Without relays and lookup, for tests: `relay=none`.
    local: bool,
}

pub(crate) fn parse(url: &str) -> Option<Target> {
    let rest = url.strip_prefix(SCHEME)?;
    let (id, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut address = EndpointAddr::new(id.parse::<EndpointId>().ok()?);
    let mut local = false;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        match pair.split_once('=')? {
            ("relay", "none") => local = true,
            ("relay", url) => address = address.with_relay_url(url.parse().ok()?),
            ("addr", socket) => address = address.with_ip_addr(socket.parse().ok()?),
            _ => {}
        }
    }
    Some(Target { address, local })
}

/// The device's end, kept from one connection to the next.
pub(crate) struct Dialer {
    key: SecretKey,
    target: Target,
    endpoint: Option<Endpoint>,
}

impl Dialer {
    pub(crate) fn new(target: Target, key: [u8; 32]) -> Self {
        Self {
            key: SecretKey::from_bytes(&key),
            target,
            endpoint: None,
        }
    }

    pub(crate) async fn dial(&mut self) -> Option<Stream> {
        let endpoint = match &self.endpoint {
            Some(endpoint) => endpoint.clone(),
            None => {
                // Segmentation offload stalls uploads on some mobile networks
                // (iroh issue 4647).
                let transport = QuicTransportConfig::builder()
                    .enable_segmentation_offload(false)
                    .build();
                let builder = if self.target.local {
                    Endpoint::builder(presets::Minimal)
                } else {
                    Endpoint::builder(presets::N0)
                };
                let endpoint = builder
                    .secret_key(self.key.clone())
                    .transport_config(transport)
                    .bind()
                    .await
                    .ok()?;
                self.endpoint.insert(endpoint).clone()
            }
        };
        let connection = endpoint
            .connect(self.target.address.clone(), ALPN)
            .await
            .ok()?;
        let (send, recv) = connection.open_bi().await.ok()?;
        Some(Stream {
            connection,
            send,
            recv,
        })
    }

    /// The network under it may have changed.
    pub(crate) async fn network_changed(&self) {
        if let Some(endpoint) = &self.endpoint {
            endpoint.network_change().await;
        }
    }

    /// Says goodbye, so that the server does not wait to notice.
    pub(crate) async fn close(self) {
        if let Some(endpoint) = self.endpoint {
            endpoint.close().await;
        }
    }
}

/// The one stream of a connection, which closes with it.
pub(crate) struct Stream {
    connection: Connection,
    send: SendStream,
    recv: RecvStream,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.connection.close(0u32.into(), b"done");
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        AsyncRead::poll_read(Pin::new(&mut self.recv), cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.send), cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.send), cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.send), cx)
    }
}
