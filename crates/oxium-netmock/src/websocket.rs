use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::{SinkExt, StreamExt};
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use parking_lot::{Mutex, RwLock};
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::protocol::{Message, Role};
use tokio_tungstenite::{WebSocketStream, client_async};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// Computes RFC 6455 `Sec-WebSocket-Accept` response header value.
pub fn compute_ws_accept_key(sec_websocket_key: &str) -> String {
    let mut sha1 = Sha1::new();
    sha1.update(sec_websocket_key.trim().as_bytes());
    sha1.update(WS_GUID.as_bytes());
    BASE64.encode(sha1.finalize())
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WsDirection {
    ClientToServer,
    ServerToClient,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapturedWsFrame {
    pub mono_ms: u64,
    pub channel_id: Option<String>,
    pub scheme: String,
    pub host: String,
    pub path_and_query: String,
    pub direction: WsDirection,
    pub payload_text: String,
    pub is_binary: bool,
}

#[derive(Clone, Debug)]
pub enum WsServerCommand {
    Text(String),
    Binary(Vec<u8>),
    Close,
}

/// Interactive mock WebSocket channel (`ws://` and `wss://`) controlled from Rust, Python, TS, or MCP.
pub struct WsMockChannel {
    pub id: String,
    pub url_path: String,
    pub host: Option<String>,
    pub dynamic: bool,
    active_conns: AtomicUsize,
    total_conns: AtomicUsize,
    closed_conns: AtomicUsize,
    pending_outbound: Mutex<VecDeque<WsServerCommand>>,
    live_senders: Mutex<Vec<mpsc::UnboundedSender<WsServerCommand>>>,
    auto_replies: RwLock<Vec<(String, String)>>,
    received_texts: RwLock<Vec<String>>,
}

impl WsMockChannel {
    pub fn new(id: String, url_path: String, host: Option<String>, dynamic: bool) -> Arc<Self> {
        Arc::new(Self {
            id,
            url_path,
            host,
            dynamic,
            active_conns: AtomicUsize::new(0),
            total_conns: AtomicUsize::new(0),
            closed_conns: AtomicUsize::new(0),
            pending_outbound: Mutex::new(VecDeque::new()),
            live_senders: Mutex::new(Vec::new()),
            auto_replies: RwLock::new(Vec::new()),
            received_texts: RwLock::new(Vec::new()),
        })
    }

    pub fn matches(&self, host: &str, path_and_query: &str) -> bool {
        let path_only = path_and_query
            .split_once('?')
            .map_or(path_and_query, |(p, _)| p);
        if path_only != self.url_path {
            return false;
        }
        if let Some(expected_host) = &self.host {
            let clean = host.split_once(':').map_or(host, |(h, _)| h);
            if !clean.eq_ignore_ascii_case(expected_host)
                && !host.eq_ignore_ascii_case(expected_host)
            {
                return false;
            }
        }
        true
    }

    /// Pushes a server-to-client frame immediately to all live sockets, or buffers it until the app connects!
    pub fn push_command(&self, cmd: WsServerCommand) {
        let mut senders = self.live_senders.lock();
        senders.retain(|tx| !tx.is_closed());
        if senders.is_empty() {
            self.pending_outbound.lock().push_back(cmd);
        } else {
            for tx in senders.iter() {
                let _ = tx.send(cmd.clone());
            }
        }
    }

    pub fn add_auto_reply(&self, match_substring: String, reply_payload: String) {
        self.auto_replies
            .write()
            .push((match_substring, reply_payload));
    }

    pub fn active_connections(&self) -> usize {
        self.active_conns.load(Ordering::Acquire)
    }

    pub fn total_connections(&self) -> usize {
        self.total_conns.load(Ordering::Acquire)
    }

    pub fn closed_connections(&self) -> usize {
        self.closed_conns.load(Ordering::Acquire)
    }

    pub fn received_texts(&self) -> Vec<String> {
        self.received_texts.read().clone()
    }
}

/// Thread-safe registry of mock WebSocket channels and captured `ws://` / `wss://` frame timeline.
#[derive(Clone, Default)]
pub struct WsHub {
    channels: Arc<RwLock<Vec<Arc<WsMockChannel>>>>,
    frames: Arc<RwLock<Vec<CapturedWsFrame>>>,
    next_id: Arc<AtomicU64>,
    extra_upstream_roots: Arc<RwLock<Vec<rustls::pki_types::CertificateDer<'static>>>>,
}

impl WsHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_channel(
        &self,
        url_path: String,
        host: Option<String>,
        dynamic: bool,
    ) -> Arc<WsMockChannel> {
        // Reuse existing dynamic channel for the same (host, url_path) if already registered in this test
        {
            let guard = self.channels.read();
            if let Some(existing) = guard
                .iter()
                .find(|c| c.url_path == url_path && c.host == host)
            {
                return Arc::clone(existing);
            }
        }
        let n = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("ws-{n}");
        let ch = WsMockChannel::new(id, url_path, host, dynamic);
        self.channels.write().push(Arc::clone(&ch));
        ch
    }

    pub fn get_channel(&self, channel_id: &str) -> Option<Arc<WsMockChannel>> {
        self.channels
            .read()
            .iter()
            .find(|c| c.id == channel_id)
            .cloned()
    }

    pub fn match_channel(&self, host: &str, path_and_query: &str) -> Option<Arc<WsMockChannel>> {
        self.channels
            .read()
            .iter()
            .find(|c| c.matches(host, path_and_query))
            .cloned()
    }

    pub fn record_frame(&self, frame: CapturedWsFrame) {
        self.frames.write().push(frame);
    }

    pub fn captured_frames(&self) -> Vec<CapturedWsFrame> {
        self.frames.read().clone()
    }

    pub fn add_upstream_root_cert(&self, cert: rustls::pki_types::CertificateDer<'static>) {
        self.extra_upstream_roots.write().push(cert);
    }

    pub fn reset_test_scope(&self) {
        self.channels.write().retain(|c| !c.dynamic);
        self.frames.write().clear();
    }
}

struct ActiveConnGuard(Arc<WsMockChannel>);
impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.active_conns.fetch_sub(1, Ordering::AcqRel);
        self.0.closed_conns.fetch_add(1, Ordering::AcqRel);
    }
}

pub async fn serve_mock_ws_upgraded(
    upgraded: Upgraded,
    channel: Arc<WsMockChannel>,
    hub: WsHub,
    scheme: String,
    host: String,
    path_and_query: String,
    epoch: Instant,
) {
    channel.total_conns.fetch_add(1, Ordering::AcqRel);
    channel.active_conns.fetch_add(1, Ordering::AcqRel);
    let _guard = ActiveConnGuard(Arc::clone(&channel));

    let ws = WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
    let (mut sink, mut stream) = ws.split();

    let (tx, mut rx) = mpsc::unbounded_channel::<WsServerCommand>();
    // Atomically drain buffered pre-connect pushes and register live sender under pending_outbound/live_senders locks
    let queued: Vec<WsServerCommand> = {
        let mut live = channel.live_senders.lock();
        live.push(tx);
        let mut pending = channel.pending_outbound.lock();
        pending.drain(..).collect()
    };

    for cmd in queued {
        if send_server_cmd(&mut sink, &hub, Some(&channel.id), &scheme, &host, &path_and_query, epoch, cmd)
            .await
            .is_err()
        {
            return;
        }
    }

    loop {
        tokio::select! {
            Some(cmd) = rx.recv() => {
                let is_close = matches!(cmd, WsServerCommand::Close);
                if send_server_cmd(&mut sink, &hub, Some(&channel.id), &scheme, &host, &path_and_query, epoch, cmd)
                    .await
                    .is_err()
                    || is_close
                {
                    break;
                }
            }
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break; };
                match msg {
                    Message::Text(txt) => {
                        let s = txt.to_string();
                        channel.received_texts.write().push(s.clone());
                        hub.record_frame(CapturedWsFrame {
                            mono_ms: epoch.elapsed().as_millis() as u64,
                            channel_id: Some(channel.id.clone()),
                            scheme: scheme.clone(),
                            host: host.clone(),
                            path_and_query: path_and_query.clone(),
                            direction: WsDirection::ClientToServer,
                            payload_text: s.clone(),
                            is_binary: false,
                        });

                        let replies: Vec<String> = channel
                            .auto_replies
                            .read()
                            .iter()
                            .filter(|(needle, _)| needle.is_empty() || s.contains(needle))
                            .map(|(_, reply)| reply.clone())
                            .collect();
                        for reply in replies {
                            if send_server_cmd(
                                &mut sink,
                                &hub,
                                Some(&channel.id),
                                &scheme,
                                &host,
                                &path_and_query,
                                epoch,
                                WsServerCommand::Text(reply),
                            )
                            .await
                            .is_err()
                            {
                                return;
                            }
                        }
                    }
                    Message::Binary(bin) => {
                        hub.record_frame(CapturedWsFrame {
                            mono_ms: epoch.elapsed().as_millis() as u64,
                            channel_id: Some(channel.id.clone()),
                            scheme: scheme.clone(),
                            host: host.clone(),
                            path_and_query: path_and_query.clone(),
                            direction: WsDirection::ClientToServer,
                            payload_text: format!("<binary {} bytes>", bin.len()),
                            is_binary: true,
                        });
                    }
                    Message::Ping(p) => {
                        let _ = sink.send(Message::Pong(p)).await;
                    }
                    Message::Close(_) => {
                        let _ = sink.close().await;
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_server_cmd<S>(
    sink: &mut S,
    hub: &WsHub,
    channel_id: Option<&str>,
    scheme: &str,
    host: &str,
    path_and_query: &str,
    epoch: Instant,
    cmd: WsServerCommand,
) -> Result<(), ()>
where
    S: futures_util::Sink<Message> + Unpin,
{
    match cmd {
        WsServerCommand::Text(txt) => {
            hub.record_frame(CapturedWsFrame {
                mono_ms: epoch.elapsed().as_millis() as u64,
                channel_id: channel_id.map(str::to_owned),
                scheme: scheme.to_owned(),
                host: host.to_owned(),
                path_and_query: path_and_query.to_owned(),
                direction: WsDirection::ServerToClient,
                payload_text: txt.clone(),
                is_binary: false,
            });
            sink.send(Message::Text(txt.into())).await.map_err(|_| ())
        }
        WsServerCommand::Binary(bin) => {
            hub.record_frame(CapturedWsFrame {
                mono_ms: epoch.elapsed().as_millis() as u64,
                channel_id: channel_id.map(str::to_owned),
                scheme: scheme.to_owned(),
                host: host.to_owned(),
                path_and_query: path_and_query.to_owned(),
                direction: WsDirection::ServerToClient,
                payload_text: format!("<binary {} bytes>", bin.len()),
                is_binary: true,
            });
            sink.send(Message::Binary(bin.into())).await.map_err(|_| ())
        }
        WsServerCommand::Close => sink.close().await.map_err(|_| ()),
    }
}

/// Relays an upgraded client WebSocket bidirectionally to a real upstream `ws://` or `wss://` server,
/// recording all inbound and outbound frames onto `WsHub`.
pub async fn relay_upstream_ws_upgraded(
    upgraded: Upgraded,
    hub: WsHub,
    ws_scheme: String,
    host: String,
    path_and_query: String,
    epoch: Instant,
) {
    let client_ws =
        WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
    let url = format!("{ws_scheme}://{host}{path_and_query}");

    if ws_scheme == "wss" {
        let default_port_host = if host.contains(':') {
            host.clone()
        } else {
            format!("{host}:443")
        };
        let Ok(tcp) = TcpStream::connect(&default_port_host).await else {
            return;
        };
        let extra_der: Vec<Vec<u8>> = hub
            .extra_upstream_roots
            .read()
            .iter()
            .map(|c| c.as_ref().to_vec())
            .collect();
        let roots = crate::proxy::build_upstream_root_store(&extra_der);
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let Ok(cfg) = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map(|b| b.with_root_certificates(roots).with_no_client_auth())
        else {
            tracing::warn!(url = %url, "failed to build TLS client config for upstream WSS relay");
            return;
        };
        let clean_host = host.split_once(':').map_or(host.as_str(), |(h, _)| h);
        let Ok(sni) = ServerName::try_from(clean_host.to_owned()) else {
            tracing::warn!(host = %clean_host, "invalid SNI hostname for upstream WSS relay");
            return;
        };
        let tls_io = match TlsConnector::from(Arc::new(cfg)).connect(sni, tcp).await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(url = %url, error = %e, "upstream WSS TLS handshake failed");
                return;
            }
        };
        let (upstream_ws, _) = match client_async(&url, tls_io).await {
            Ok(res) => res,
            Err(e) => {
                tracing::warn!(url = %url, error = %e, "upstream WSS handshake failed");
                return;
            }
        };
        bridge_ws_pair(client_ws, upstream_ws, hub, ws_scheme, host, path_and_query, epoch).await;
    } else {
        let default_port_host = if host.contains(':') {
            host.clone()
        } else {
            format!("{host}:80")
        };
        let Ok(tcp) = TcpStream::connect(&default_port_host).await else {
            return;
        };
        let Ok((upstream_ws, _)) = client_async(&url, tcp).await else {
            return;
        };
        bridge_ws_pair(client_ws, upstream_ws, hub, ws_scheme, host, path_and_query, epoch).await;
    }
}

async fn bridge_ws_pair<C, U>(
    client_ws: WebSocketStream<C>,
    upstream_ws: WebSocketStream<U>,
    hub: WsHub,
    ws_scheme: String,
    host: String,
    path_and_query: String,
    epoch: Instant,
) where
    C: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    U: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut c_sink, mut c_stream) = client_ws.split();
    let (mut u_sink, mut u_stream) = upstream_ws.split();

    loop {
        tokio::select! {
            c_msg = c_stream.next() => {
                let Some(Ok(msg)) = c_msg else {
                    let _ = u_sink.close().await;
                    break;
                };
                log_relayed_msg(&hub, &ws_scheme, &host, &path_and_query, WsDirection::ClientToServer, &msg, epoch);
                let is_close = matches!(msg, Message::Close(_));
                if u_sink.send(msg).await.is_err() || is_close {
                    break;
                }
            }
            u_msg = u_stream.next() => {
                let Some(Ok(msg)) = u_msg else {
                    let _ = c_sink.close().await;
                    break;
                };
                log_relayed_msg(&hub, &ws_scheme, &host, &path_and_query, WsDirection::ServerToClient, &msg, epoch);
                let is_close = matches!(msg, Message::Close(_));
                if c_sink.send(msg).await.is_err() || is_close {
                    break;
                }
            }
        }
    }
}

fn log_relayed_msg(
    hub: &WsHub,
    scheme: &str,
    host: &str,
    path_and_query: &str,
    direction: WsDirection,
    msg: &Message,
    epoch: Instant,
) {
    match msg {
        Message::Text(txt) => hub.record_frame(CapturedWsFrame {
            mono_ms: epoch.elapsed().as_millis() as u64,
            channel_id: None,
            scheme: scheme.to_owned(),
            host: host.to_owned(),
            path_and_query: path_and_query.to_owned(),
            direction,
            payload_text: txt.to_string(),
            is_binary: false,
        }),
        Message::Binary(bin) => hub.record_frame(CapturedWsFrame {
            mono_ms: epoch.elapsed().as_millis() as u64,
            channel_id: None,
            scheme: scheme.to_owned(),
            host: host.to_owned(),
            path_and_query: path_and_query.to_owned(),
            direction,
            payload_text: format!("<binary {} bytes>", bin.len()),
            is_binary: true,
        }),
        _ => {}
    }
}
