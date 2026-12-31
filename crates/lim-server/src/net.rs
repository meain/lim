//! The WebSocket side: one JSON value per text frame.

use std::collections::HashSet;
use std::net::{SocketAddr, TcpListener as StdListener};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use lim_proto::*;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::remote::{self, Reach};
use crate::{attachment, commands, git, terminal};

use crate::{Inner, content_node, error, internal};

/// A client this far behind is dropped; it reconnects and catches up.
const BACKLOG: usize = 20_000;
/// Frames a client may have waiting and still be sent screens.
const SCREENS_WAITING: usize = 64;
const MAX_FRAME: usize = 16 << 20;
/// What may be read before the hello is accepted.
const UNKNOWN: usize = 64 << 10;

/// What a connection has to show.
pub(crate) enum Who {
    /// On TCP: the token.
    Token,
    /// Over iroh, which has proved the device's key: that it is paired.
    Device {
        id: String,
        /// Held until it is let in.
        _permit: tokio::sync::OwnedSemaphorePermit,
    },
}

/// A stream that fails after [`UNKNOWN`] bytes, until it is opened.
struct Gate<S> {
    inner: S,
    left: Arc<AtomicUsize>,
}

impl<S: AsyncRead + Unpin> AsyncRead for Gate<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let left = self.left.load(Ordering::Relaxed);
        if left == 0 {
            return Poll::Ready(Err(std::io::Error::other("too much before the hello")));
        }
        let before = buf.filled().len();
        let read = Pin::new(&mut self.inner).poll_read(cx, buf);
        if left != usize::MAX {
            let got = buf.filled().len() - before;
            self.left.store(left.saturating_sub(got), Ordering::Relaxed);
        }
        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Gate<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

pub(crate) struct Subscriber {
    id: u64,
    nodes: HashSet<NodeId>,
    /// Terminals whose changes were skipped, to be sent whole.
    stale: HashSet<NodeId>,
    /// Whose `/` commands it follows.
    slash: Vec<Slash>,
    tx: mpsc::Sender<ServerFrame>,
}

/// A harness and directory a client asked about, and what those are here.
#[derive(Clone, PartialEq)]
struct Slash {
    asked: (String, String),
    harness: String,
    cwd: String,
}

impl Subscriber {
    fn send(&self, frame: ServerFrame) -> bool {
        self.tx.try_send(frame).is_ok()
    }

    /// Whether to keep the subscriber.
    pub(crate) fn send_event(&mut self, envelope: &Envelope) -> bool {
        match content_node(&envelope.event) {
            Some(node) if !self.nodes.contains(node) => true,
            _ => self.send(ServerFrame::Event {
                envelope: Box::new(envelope.clone()),
            }),
        }
    }

    /// Whether to keep the subscriber.
    pub(crate) fn send_slash_commands(
        &self,
        harness: &str,
        cwd: &str,
        commands: &[SlashCommand],
    ) -> bool {
        self.slash
            .iter()
            .filter(|s| s.harness == harness && s.cwd == cwd)
            .all(|s| {
                self.send(ServerFrame::SlashCommands {
                    harness: s.asked.0.clone(),
                    cwd: s.asked.1.clone(),
                    commands: commands.to_vec(),
                })
            })
    }
}

impl Subscriber {
    /// Screens are only worth their latest state, so a client that is behind
    /// skips some and gets the whole screen when it has caught up.
    pub(crate) fn send_screen(
        &mut self,
        node: &NodeId,
        update: Option<&Screen>,
        full: impl FnOnce() -> Option<Screen>,
    ) -> bool {
        if !self.nodes.contains(node) {
            return true;
        }
        if self.tx.capacity() < BACKLOG - SCREENS_WAITING {
            if update.is_some() {
                self.stale.insert(node.clone());
            }
            return true;
        }
        let screen = if self.stale.remove(node) {
            full()
        } else {
            update.cloned()
        };
        screen.is_none_or(|screen| {
            self.send(ServerFrame::Screen {
                node: node.clone(),
                screen: Box::new(screen),
            })
        })
    }
}

/// The running listeners. Dropping it closes them and every connection.
pub struct NetHandle {
    addrs: Vec<SocketAddr>,
    stop: watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
    remote: remote::Address,
}

impl NetHandle {
    /// The address of each listener, loopback first.
    pub fn addrs(&self) -> &[SocketAddr] {
        &self.addrs
    }

    /// Where paired devices reach it over iroh, while it is up.
    pub fn remote_address(&self) -> Option<iroh::EndpointAddr> {
        self.remote.lock().expect("not poisoned").clone()
    }

    /// Blocks until the process is asked to stop.
    pub fn wait(mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for NetHandle {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Binds loopback, and the asked address as well when it is not covered by it.
fn bind(listen: SocketAddr) -> std::io::Result<Vec<StdListener>> {
    let mut listeners = Vec::new();
    if listen.ip().is_loopback() || listen.ip().is_unspecified() {
        listeners.push(StdListener::bind(listen)?);
    } else {
        let local = StdListener::bind(("127.0.0.1", listen.port()))?;
        let port = local.local_addr()?.port();
        listeners.push(local);
        listeners.push(StdListener::bind((listen.ip(), port))?);
    }
    for l in &listeners {
        l.set_nonblocking(true)?;
    }
    Ok(listeners)
}

pub(crate) fn start(inner: Arc<Inner>, reach: Reach) -> Result<NetHandle, Error> {
    let listen = inner.config.listen;
    let listeners = bind(listen).map_err(|e| {
        error(
            ErrorCode::Internal,
            format!("cannot listen on {listen}: {e}"),
        )
    })?;
    let addrs = listeners
        .iter()
        .map(|l| l.local_addr())
        .collect::<Result<_, _>>()
        .map_err(internal)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(internal)?;
    let (stop, stopped) = watch::channel(false);
    let address = remote::Address::default();
    let remote = address.clone();
    let thread = std::thread::spawn(move || {
        runtime.block_on(async {
            for listener in listeners {
                match TcpListener::from_std(listener) {
                    Ok(listener) => {
                        tokio::spawn(accept(inner.clone(), listener, stopped.clone()));
                    }
                    Err(e) => eprintln!("lim-server: {e}"),
                }
            }
            remote::run(inner, reach, remote, stopped).await;
        });
        // Dropping the runtime drops every connection.
    });
    Ok(NetHandle {
        addrs,
        stop,
        thread: Some(thread),
        remote: address,
    })
}

async fn accept(inner: Arc<Inner>, listener: TcpListener, stopped: watch::Receiver<bool>) {
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                let inner = inner.clone();
                let stopped = stopped.clone();
                tokio::spawn(async move {
                    let mut stopped = stopped;
                    tokio::select! {
                        result = connection(inner, stream, Who::Token) => {
                            if let Err(e) = result {
                                eprintln!("lim-server: {peer}: {e}");
                            }
                        }
                        _ = stopped.wait_for(|s| *s) => {}
                    }
                });
            }
            Err(e) => {
                eprintln!("lim-server: accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

/// Compares in a time that does not depend on where they differ.
pub(crate) fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

pub(crate) async fn connection<S: AsyncRead + AsyncWrite + Unpin + Send>(
    inner: Arc<Inner>,
    stream: S,
    who: Who,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let left = Arc::new(AtomicUsize::new(UNKNOWN));
    let stream = Gate {
        inner: stream,
        left: left.clone(),
    };
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_FRAME);
    config.max_frame_size = Some(MAX_FRAME);
    let ws = tokio::time::timeout(
        Duration::from_secs(10),
        tokio_tungstenite::accept_async_with_config(stream, Some(config)),
    )
    .await??;
    let (mut sink, mut source) = ws.split();
    let first = tokio::time::timeout(Duration::from_secs(10), source.next()).await?;
    let Some(Ok(Message::Text(first))) = first else {
        return Ok(());
    };
    let hello = match serde_json::from_str::<ClientFrame>(&first) {
        Ok(ClientFrame::Hello(hello)) => Ok(hello),
        _ => Err(error(ErrorCode::Invalid, "expected hello")),
    };
    let hello = hello.and_then(|hello| {
        if hello.protocol != PROTOCOL_VERSION {
            Err(error(
                ErrorCode::Version,
                format!(
                    "the server speaks protocol {PROTOCOL_VERSION}, not {}",
                    hello.protocol
                ),
            ))
        } else {
            match &who {
                Who::Token if !same_token(&hello.token, &inner.config.token) => {
                    Err(error(ErrorCode::Unauthorized, "wrong token"))
                }
                Who::Device { id, .. }
                    if !remote::admit(&inner.config.data_dir, id, &hello.token, &hello.client) =>
                {
                    Err(error(ErrorCode::Unauthorized, "this device is not paired"))
                }
                _ => Ok(hello),
            }
        }
    });
    let hello = match hello {
        Ok(hello) => hello,
        Err(error) => {
            let frame = serde_json::to_string(&ServerFrame::Refused { error })?;
            sink.send(Message::text(frame)).await?;
            sink.close().await?;
            return Ok(());
        }
    };
    left.store(usize::MAX, Ordering::Relaxed);
    drop(who);
    let (tx, mut rx) = mpsc::channel(BACKLOG);
    let id = u64::from_le_bytes(uuid::Uuid::new_v4().as_bytes()[..8].try_into()?);
    {
        // Under one lock, so that no event falls between the state sent here
        // and the events that follow.
        let mut state = inner.state();
        state.flush();
        let head = state.replica.seq();
        let tail = match hello.last_seq {
            Some(seq) => state.store.tail(seq, head)?,
            None => None,
        };
        let subscriber = Subscriber {
            id,
            nodes: HashSet::new(),
            stale: HashSet::new(),
            slash: Vec::new(),
            tx,
        };
        subscriber.send(ServerFrame::Welcome {
            protocol: PROTOCOL_VERSION,
            server: format!("lim-server {}", env!("CARGO_PKG_VERSION")),
            resumed: tail.is_some(),
        });
        match tail {
            Some(events) => {
                for envelope in events {
                    subscriber.send(ServerFrame::Event {
                        envelope: Box::new(envelope),
                    });
                }
            }
            None => {
                let mut snapshot = state.replica.snapshot([]);
                snapshot.harnesses = inner.offered();
                subscriber.send(ServerFrame::Snapshot {
                    snapshot: Box::new(snapshot),
                });
            }
        }
        state.subscribers.push(subscriber);
    }
    // Ends when the server drops the subscriber, so a slow client is closed.
    let writer = async move {
        while let Some(frame) = rx.recv().await {
            let text = serde_json::to_string(&frame)?;
            sink.send(Message::text(text)).await?;
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    };
    let reader = async {
        while let Some(message) = source.next().await {
            let Message::Text(text) = message? else {
                continue;
            };
            match serde_json::from_str::<ClientFrame>(&text) {
                Ok(frame) => handle(&inner, id, frame).await?,
                Err(e) => eprintln!("lim-server: unreadable frame: {e}"),
            }
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    };
    let result = tokio::select! {
        r = writer => r,
        r = reader => r,
    };
    inner.state().subscribers.retain(|s| s.id != id);
    result
}

/// A file of an agent's changes: only those, so that a client cannot read
/// whatever else the snapshot holds.
fn file(inner: &Inner, node: &NodeId, path: &str) -> Result<Option<(String, Vec<String>)>, String> {
    let (cwd, changes) = {
        let state = inner.state();
        let cwd = state.replica.node(node).and_then(Node::agent);
        let cwd = cwd.ok_or("that is not an agent")?.cwd.clone();
        let changes = state.store.changes(node).map_err(|e| e.to_string())?;
        (cwd, changes.ok_or("there are no changes")?)
    };
    if !changes.files.iter().any(|f| f.path == path) {
        return Err(format!("{path} is not among the changes"));
    }
    let lines = git::file(inner, Path::new(&cwd), &changes.end, path)?;
    Ok(lines.map(|lines| (changes.end, lines)))
}

async fn handle(
    inner: &Arc<Inner>,
    client: u64,
    frame: ClientFrame,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let inner = inner.clone();
    // The lock and SQLite block.
    tokio::task::spawn_blocking(move || {
        // Commands are answered after their events, through the same queue.
        let reply = |frame: ServerFrame| {
            let mut state = inner.state();
            state
                .subscribers
                .retain(|s| s.id != client || s.send(frame.clone()));
        };
        match frame {
            ClientFrame::Hello(_) => {}
            ClientFrame::Command { id, command } => {
                let server = crate::Server {
                    inner: inner.clone(),
                };
                reply(match server.execute(id.clone(), *command, Actor::User) {
                    Ok(created) => ServerFrame::Done {
                        command: id,
                        created,
                    },
                    Err(error) => ServerFrame::Failed { command: id, error },
                });
            }
            ClientFrame::Subscribe { node } => {
                let mut state = inner.state();
                if let Ok(Some(detail)) = state.detail(&node) {
                    // The others are brought up to date first, so that what
                    // follows is the same for all.
                    state.send_screen(&node);
                    let screen = match state.terminals.get(&node) {
                        Some(terminal) => terminal.full(),
                        None => terminal::load(&inner.config.data_dir, &node).map(|s| s.screen()),
                    };
                    state.subscribers.retain_mut(|s| {
                        if s.id != client {
                            return true;
                        }
                        s.nodes.insert(node.clone());
                        s.send(ServerFrame::Detail {
                            detail: Box::new(detail.clone()),
                        }) && screen.clone().is_none_or(|screen| {
                            s.send(ServerFrame::Screen {
                                node: node.clone(),
                                screen: Box::new(screen),
                            })
                        })
                    });
                }
            }
            ClientFrame::Unsubscribe { node } => {
                let mut state = inner.state();
                if let Some(s) = state.subscribers.iter_mut().find(|s| s.id == client) {
                    s.nodes.remove(&node);
                }
            }
            ClientFrame::Input { node, data } => {
                if let Some(terminal) = inner.state().terminals.get(&node) {
                    terminal.write(data.into_bytes());
                }
            }
            ClientFrame::Resize { node, rows, cols } => {
                if let Some(terminal) = inner.state().terminals.get(&node) {
                    terminal.resize(rows, cols);
                }
            }
            ClientFrame::Scrollback { node } => {
                let lines = {
                    let state = inner.state();
                    match state.terminals.get(&node) {
                        Some(terminal) => terminal.scrollback(),
                        None => terminal::load(&inner.config.data_dir, &node)
                            .map(|s| s.scrollback())
                            .unwrap_or_default(),
                    }
                };
                reply(ServerFrame::Scrollback { node, lines });
            }
            ClientFrame::SlashCommands { harness, cwd } => {
                // One that cannot be used has none, which is not worth an error.
                let start = inner.state().replica.start_options().clone();
                let found = commands::harness_id(&inner, &start, &harness)
                    .and_then(|h| Ok((h, commands::working_directory(&inner, &start, &cwd)?)));
                let mut state = inner.state();
                let mut known = Vec::new();
                if let Ok((id, directory)) = found {
                    known = state
                        .store
                        .slash_commands(&id, &directory)
                        .unwrap_or_default();
                    let slash = Slash {
                        asked: (harness.clone(), cwd.clone()),
                        harness: id,
                        cwd: directory,
                    };
                    if let Some(s) = state.subscribers.iter_mut().find(|s| s.id == client)
                        && !s.slash.contains(&slash)
                    {
                        s.slash.push(slash);
                    }
                }
                state.subscribers.retain(|s| {
                    s.id != client
                        || s.send(ServerFrame::SlashCommands {
                            harness: harness.clone(),
                            cwd: cwd.clone(),
                            commands: known.clone(),
                        })
                });
            }
            ClientFrame::File { node, path } => match file(&inner, &node, &path) {
                Ok(Some((end, lines))) => reply(ServerFrame::File {
                    node,
                    path,
                    end,
                    lines,
                }),
                Ok(None) => {}
                Err(e) => eprintln!("lim-server: file: {e}"),
            },
            ClientFrame::Attachment { name } => {
                let data = attachment::read(&inner.config.data_dir, &name);
                reply(ServerFrame::Attachment { name, data });
            }
            ClientFrame::Page {
                node,
                before,
                limit,
            } => {
                let state = inner.state();
                match state.store.page(&node, Some(&before), limit.clamp(1, 500)) {
                    Ok((items, more_before)) => {
                        drop(state);
                        reply(ServerFrame::Page {
                            node,
                            items,
                            more_before,
                        });
                    }
                    Err(e) => eprintln!("lim-server: page: {e}"),
                }
            }
        }
    })
    .await?;
    Ok(())
}
