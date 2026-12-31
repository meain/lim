//! The thread that owns the socket.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use lim_proto::{
    ClientFrame, Command, CommandId, Error, ErrorCode, Hello, NodeId, PROTOCOL_VERSION, Seq,
    ServerFrame,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, interval, sleep, sleep_until, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::{Endpoint, Incoming, PAGE_SIZE, Request, error};

const FIRST_DELAY: Duration = Duration::from_millis(100);
const MAX_DELAY: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A ping is sent this often, and a connection silent for three is dropped.
const PING: Duration = Duration::from_secs(15);
/// How long a connection has to answer when asked whether it is still there.
const PROOF: Duration = Duration::from_secs(4);
/// Snapshots of a big tree exceed the library's defaults.
const MAX_FRAME: usize = 256 << 20;

/// What the WebSocket runs over.
pub(crate) trait Pipe: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Pipe for T {}

type Socket = WebSocketStream<Box<dyn Pipe>>;

/// How the server is reached.
pub(crate) enum Route {
    /// At the url, over TCP.
    Tcp,
    #[cfg(feature = "remote")]
    Remote(Box<crate::remote::Dialer>),
}

impl Route {
    async fn pipe(&mut self, url: &str) -> Option<Box<dyn Pipe>> {
        match self {
            Route::Tcp => {
                let authority = url.strip_prefix("ws://")?.split('/').next()?;
                let stream = TcpStream::connect(authority).await.ok()?;
                stream.set_nodelay(true).ok()?;
                Some(Box::new(stream))
            }
            #[cfg(feature = "remote")]
            Route::Remote(dialer) => Some(Box::new(dialer.dial().await?)),
        }
    }

    /// The url of the WebSocket request.
    fn request<'a>(&self, url: &'a str) -> &'a str {
        match self {
            Route::Tcp => url,
            // Only its shape matters: the stream is already to the server.
            #[cfg(feature = "remote")]
            Route::Remote(_) => "ws://lim/",
        }
    }
}

pub(crate) struct Out {
    events: Sender<Incoming>,
    woken: Arc<AtomicBool>,
    wake: Box<dyn Fn() + Send>,
}

impl Out {
    pub(crate) fn new(
        events: Sender<Incoming>,
        woken: Arc<AtomicBool>,
        wake: Box<dyn Fn() + Send>,
    ) -> Self {
        Self {
            events,
            woken,
            wake,
        }
    }

    fn push(&self, incoming: Incoming) {
        if self.events.send(incoming).is_ok() && !self.woken.swap(true, Ordering::SeqCst) {
            (self.wake)();
        }
    }
}

/// What outlives a connection.
#[derive(Default)]
struct State {
    last_seq: Option<Seq>,
    subscribed: BTreeSet<NodeId>,
    /// Harness and directory pairs whose `/` commands are followed.
    slash: BTreeSet<(String, String)>,
    /// Unacknowledged, oldest first.
    pending: Vec<(CommandId, Command)>,
}

/// The client was dropped.
struct Gone;

enum End {
    Gone,
    Lost,
    Refused(Error),
}

pub(crate) fn spawn(
    endpoint: Endpoint,
    route: Route,
    requests: UnboundedReceiver<Request>,
    out: Out,
) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("lim-client".into())
        .spawn(move || runtime.block_on(run(endpoint, route, requests, out)))?;
    Ok(())
}

async fn run(endpoint: Endpoint, mut route: Route, requests: UnboundedReceiver<Request>, out: Out) {
    keep(&endpoint, &mut route, requests, out).await;
    #[cfg(feature = "remote")]
    if let Route::Remote(dialer) = route {
        let _ = timeout(Duration::from_secs(1), dialer.close()).await;
    }
}

async fn keep(
    endpoint: &Endpoint,
    route: &mut Route,
    mut requests: UnboundedReceiver<Request>,
    out: Out,
) {
    let mut state = State::default();
    let mut delay = FIRST_DELAY;
    loop {
        let mut welcomed = false;
        let session = session(
            endpoint,
            route,
            &mut state,
            &mut requests,
            &out,
            &mut welcomed,
        );
        let end = session.await;
        if welcomed {
            out.push(Incoming::Disconnected);
            delay = FIRST_DELAY;
        }
        match end {
            End::Gone => return,
            End::Refused(error) => return refused(error, state, requests, out).await,
            End::Lost => {}
        }
        let wait = sleep(delay);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                () = &mut wait => break,
                request = requests.recv() => match request {
                    None => return,
                    Some(Request::Retry) => break,
                    Some(request) => { state.note(request); }
                },
            }
        }
        delay = (delay * 2).min(MAX_DELAY);
    }
}

/// Nothing will be sent again: every command fails with the reason.
async fn refused(error: Error, state: State, mut requests: UnboundedReceiver<Request>, out: Out) {
    out.push(Incoming::Refused(error.clone()));
    let fail = |command| {
        out.push(Incoming::Frame(ServerFrame::Failed {
            command,
            error: error.clone(),
        }));
    };
    state.pending.into_iter().for_each(|(id, _)| fail(id));
    while let Some(request) = requests.recv().await {
        if let Request::Command(id, _) = request {
            fail(id);
        }
    }
}

impl State {
    /// Records a request, and returns the frame to send if connected.
    fn note(&mut self, request: Request) -> Option<ClientFrame> {
        Some(match request {
            Request::Command(id, command) => {
                self.pending.push((id.clone(), (*command).clone()));
                ClientFrame::Command { id, command }
            }
            Request::Subscribe(node) => {
                self.subscribed.insert(node.clone());
                ClientFrame::Subscribe { node }
            }
            Request::Unsubscribe(node) => {
                self.subscribed.remove(&node);
                ClientFrame::Unsubscribe { node }
            }
            Request::Page(node, before) => ClientFrame::Page {
                node,
                before,
                limit: PAGE_SIZE,
            },
            Request::File(node, path) => ClientFrame::File { node, path },
            Request::Input(node, data) => ClientFrame::Input { node, data },
            Request::Resize(node, rows, cols) => ClientFrame::Resize { node, rows, cols },
            Request::Scrollback(node) => ClientFrame::Scrollback { node },
            Request::Attachment(name) => ClientFrame::Attachment { name },
            Request::SlashCommands(harness, cwd) => {
                self.slash.insert((harness.clone(), cwd.clone()));
                ClientFrame::SlashCommands { harness, cwd }
            }
            Request::Retry => return None,
        })
    }

    /// Keeps track of what has been received.
    fn saw(&mut self, frame: &ServerFrame) {
        match frame {
            // A snapshot may go back, if the server lost its log.
            ServerFrame::Snapshot { snapshot } => self.last_seq = Some(snapshot.seq),
            ServerFrame::Event { envelope } => self.last_seq = self.last_seq.max(envelope.seq),
            ServerFrame::Done { command, .. } | ServerFrame::Failed { command, .. } => {
                self.pending.retain(|(id, _)| id != command);
            }
            _ => {}
        }
    }
}

async fn send(socket: &mut Socket, frame: &ClientFrame) -> Result<(), End> {
    let text = serde_json::to_string(frame).map_err(|_| End::Lost)?;
    match timeout(PING * 2, socket.send(Message::text(text))).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(End::Lost),
    }
}

/// Connects and says hello, giving up on a dropped client.
async fn open(
    endpoint: &Endpoint,
    route: &mut Route,
    state: &mut State,
    requests: &mut UnboundedReceiver<Request>,
) -> Result<Socket, End> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    // Looped, as one begun before the phone slept may never get anywhere.
    loop {
        #[cfg(feature = "remote")]
        if let Route::Remote(dialer) = &*route {
            dialer.network_changed().await;
        }
        let connecting = timeout(CONNECT_TIMEOUT, async {
            let url = route.request(&endpoint.url);
            let pipe = route.pipe(&endpoint.url).await?;
            tokio_tungstenite::client_async_with_config(url, pipe, Some(config))
                .await
                .ok()
        });
        tokio::pin!(connecting);
        loop {
            tokio::select! {
                connected = &mut connecting => {
                    return match connected {
                        Ok(Some((socket, _))) => Ok(socket),
                        _ => Err(End::Lost),
                    };
                }
                request = requests.recv() => match request {
                    None => return Err(End::Gone),
                    Some(Request::Retry) => break,
                    Some(request) => { state.note(request); }
                },
            }
        }
    }
}

async fn session(
    endpoint: &Endpoint,
    route: &mut Route,
    state: &mut State,
    requests: &mut UnboundedReceiver<Request>,
    out: &Out,
    welcomed: &mut bool,
) -> End {
    match drive(endpoint, route, state, requests, out, welcomed).await {
        Ok(Gone) => End::Gone,
        Err(end) => end,
    }
}

async fn drive(
    endpoint: &Endpoint,
    route: &mut Route,
    state: &mut State,
    requests: &mut UnboundedReceiver<Request>,
    out: &Out,
    welcomed: &mut bool,
) -> Result<Gone, End> {
    let mut socket = open(endpoint, route, state, requests).await?;
    let hello = ClientFrame::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        token: endpoint.token.clone(),
        client: endpoint.client.clone(),
        last_seq: state.last_seq,
    });
    send(&mut socket, &hello).await?;

    let mut ping = interval(PING);
    let mut heard = Instant::now();
    // When it has to have answered.
    let mut proof: Option<Instant> = None;
    loop {
        tokio::select! {
            message = socket.next() => {
                let Some(Ok(message)) = message else { return Err(End::Lost) };
                heard = Instant::now();
                proof = None;
                let Message::Text(text) = message else { continue };
                // Frames from a newer server that do not parse are skipped.
                let Ok(frame) = serde_json::from_str::<ServerFrame>(&text) else { continue };
                match frame {
                    ServerFrame::Refused { error } => return Err(End::Refused(error)),
                    ServerFrame::Welcome { protocol, .. } => {
                        if protocol != PROTOCOL_VERSION {
                            let message = format!("the server speaks protocol {protocol}");
                            return Err(End::Refused(error(ErrorCode::Version, message)));
                        }
                        *welcomed = true;
                        out.push(Incoming::Connected);
                        for node in &state.subscribed {
                            send(&mut socket, &ClientFrame::Subscribe { node: node.clone() }).await?;
                        }
                        for (harness, cwd) in &state.slash {
                            let frame = ClientFrame::SlashCommands {
                                harness: harness.clone(),
                                cwd: cwd.clone(),
                            };
                            send(&mut socket, &frame).await?;
                        }
                        for (id, command) in &state.pending {
                            let frame = ClientFrame::Command {
                                id: id.clone(),
                                command: Box::new(command.clone()),
                            };
                            send(&mut socket, &frame).await?;
                        }
                    }
                    frame => {
                        state.saw(&frame);
                        out.push(Incoming::Frame(frame));
                    }
                }
            }
            request = requests.recv() => {
                let Some(request) = request else {
                    let _ = timeout(Duration::from_secs(1), socket.close(None)).await;
                    return Ok(Gone);
                };
                // Its network may be another one by now.
                #[cfg(feature = "remote")]
                if matches!(request, Request::Retry)
                    && let Route::Remote(dialer) = &*route
                {
                    dialer.network_changed().await;
                }
                // A phone that slept may hold a connection that is long dead.
                if matches!(request, Request::Retry) && proof.is_none() {
                    let ping = socket.send(Message::Ping(Default::default()));
                    if !matches!(timeout(PROOF, ping).await, Ok(Ok(()))) {
                        return Err(End::Lost);
                    }
                    proof = Some(Instant::now() + PROOF);
                }
                // Before the welcome it is only recorded, and sent then.
                if let Some(frame) = state.note(request)
                    && *welcomed
                {
                    send(&mut socket, &frame).await?;
                }
            }
            () = sleep_until(proof.unwrap_or(heard)), if proof.is_some() => {
                return Err(End::Lost);
            }
            _ = ping.tick() => {
                if heard.elapsed() > PING * 3 {
                    return Err(End::Lost);
                }
                let ping = socket.send(Message::Ping(Default::default()));
                if !matches!(timeout(PING, ping).await, Ok(Ok(()))) {
                    return Err(End::Lost);
                }
            }
        }
    }
}
