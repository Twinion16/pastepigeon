//! HTTP server for the phone web client plus the WebSocket bridge that
//! tunnels binary WebSocket frames to the existing loopback Noise/TCP handler.
//!
//! The server always listens on the LAN (plain `http://` on the web port). For
//! far-from-home use the user may forward a tunnel or VPN hostname to that
//! port and save it as `remote_web_url`; that single origin is then also
//! accepted on `/ws`.
//!
//! Hardening:
//! - static assets only, embedded at compile time, with CSP and `no-store`;
//! - `/ws` rejects foreign `Origin` headers, non-IP/non-localhost `Host`
//!   headers and anything that does not exactly match the one configured
//!   remote web origin (cross-site WebSocket and DNS-rebinding protection);
//! - per-IP upgrade rate limiting and a global connection semaphore;
//! - graceful shutdown broadcasts to active WebSockets instead of waiting on
//!   them, so toggling settings can never hang on a connected phone.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener as StdTcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use pigeon_core::normalize_host;
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream as TokioTcpStream;
use tokio::sync::{watch, Semaphore};

use crate::rate_limit::RateLimiter;
use crate::state::{AppState, LockExt, WebListenState};

const INDEX_HTML: &[u8] = include_bytes!("../../../../apps/web/dist/index.html");
const APP_JS: &[u8] = include_bytes!("../../../../apps/web/dist/app.js");
const APP_CSS: &[u8] = include_bytes!("../../../../apps/web/dist/app.css");
const MAX_WS_MESSAGE: usize = 256 * 1024;
const MAX_BRIDGE_CONNECTIONS: usize = 16;
const WS_RATE_LIMIT: u32 = 20;
const WS_RATE_WINDOW: Duration = Duration::from_secs(10);
/// Upper bound on how long a settings change waits for the old listener to
/// stop before detaching it and starting the replacement.
const SHUTDOWN_WAIT: Duration = Duration::from_millis(1500);

type IncomingHandler = Arc<dyn Fn(std::net::TcpStream) + Send + Sync + 'static>;

fn default_scheme_port(scheme: &str) -> u16 {
    if scheme == "https" {
        443
    } else {
        80
    }
}

/// Split an `http://` or `https://` prefix (case-insensitive) from the rest.
fn scheme_prefix(value: &str) -> Option<(&'static str, &str)> {
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("https://") {
        Some(("https", &value[8..]))
    } else if lower.starts_with("http://") {
        Some(("http", &value[7..]))
    } else {
        None
    }
}

/// Parse a `host[:port]` authority, defaulting the port when omitted.
/// Returns the canonical host (unbracketed and lowercased) and effective port.
fn parse_authority(value: &str, default_port: u16) -> Option<(String, u16)> {
    if value.is_empty()
        || value.len() > 255
        || value.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '?' | '#' | '@' | ',')
        })
    {
        return None;
    }
    fn parse_port(text: &str) -> Option<u16> {
        if text.is_empty() || text.len() > 5 || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port: u16 = text.parse().ok()?;
        (port != 0).then_some(port)
    }
    if let Some(rest) = value.strip_prefix('[') {
        let end = rest.find(']')?;
        let inside = &rest[..end];
        let after = &rest[end + 1..];
        let host = normalize_host(&format!("[{inside}]")).ok()?;
        let port = if after.is_empty() {
            default_port
        } else {
            parse_port(after.strip_prefix(':')?)?
        };
        return Some((host, port));
    }
    match value.matches(':').count() {
        0 => Some((normalize_host(value).ok()?, default_port)),
        1 => {
            let (host, port) = value.rsplit_once(':')?;
            Some((normalize_host(host).ok()?, parse_port(port)?))
        }
        _ => None,
    }
}

/// A user-configured phone web URL for far-from-home use, e.g.
/// `https://pc.example.com` or `http://my-pc.tailnet.ts.net:47825`.
///
/// Only an origin is accepted: scheme (`http`/`https`), host and optional
/// port, with an optional single trailing slash. The web client itself is
/// still served by this PC; a tunnel, VPN or port-forward is expected to
/// forward that hostname to the local web port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteWebOrigin {
    /// `"http"` or `"https"`.
    pub scheme: String,
    /// Canonical host without brackets: IPv4 literal, compressed IPv6 or
    /// lowercased DNS name.
    pub host: String,
    /// Effective port (defaults to 80 for http, 443 for https).
    pub port: u16,
}

impl RemoteWebOrigin {
    /// Parse and canonicalise an entered or saved remote web URL. Blank input
    /// means "not configured" (`Ok(None)`).
    pub fn parse(input: &str) -> Result<Option<Self>, String> {
        const SHAPE: &str =
            "Phone web URL must look like https://your-host or http://host:port (no path).";
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let Some((scheme, rest)) = scheme_prefix(trimmed) else {
            return Err("Phone web URL must start with https:// or http://.".into());
        };
        let authority = rest.strip_suffix('/').unwrap_or(rest);
        let (host, port) = parse_authority(authority, default_scheme_port(scheme))
            .ok_or_else(|| SHAPE.to_string())?;
        Ok(Some(Self {
            scheme: scheme.to_string(),
            host,
            port,
        }))
    }

    /// Canonical text form without a trailing slash and without a redundant
    /// default port.
    pub fn canonical(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == default_scheme_port(&self.scheme) {
            format!("{}://{host}", self.scheme)
        } else {
            format!("{}://{host}:{}", self.scheme, self.port)
        }
    }

    /// Whether a `Host` header authority (`host` or `host:port`) denotes this
    /// origin. A missing port means the scheme's default port.
    pub fn authority_matches(&self, value: &str) -> bool {
        match parse_authority(value, default_scheme_port(&self.scheme)) {
            Some((host, port)) => host == self.host && port == self.port,
            None => false,
        }
    }

    /// Whether an `Origin` header value (`scheme://host[:port]`) denotes this
    /// origin. Scheme, host and effective port must all match.
    pub fn origin_matches(&self, origin: &str) -> bool {
        let Some((scheme, rest)) = scheme_prefix(origin) else {
            return false;
        };
        scheme == self.scheme && self.authority_matches(rest)
    }
}

#[derive(Clone)]
struct WebCtx {
    incoming: IncomingHandler,
    limit: Arc<Semaphore>,
    active: Arc<AtomicUsize>,
    rate: Arc<RateLimiter>,
    shutdown: watch::Receiver<bool>,
    /// TCP port the web server is bound to, used to validate Host/Origin.
    port: u16,
    /// Optional configured remote web origin accepted on `/ws` in addition to
    /// the local LAN/loopback origin.
    remote: Option<RemoteWebOrigin>,
}

pub struct WebServerHandle {
    shutdown: Option<watch::Sender<bool>>,
    done: Option<Receiver<()>>,
}

pub type ManagedWeb = std::sync::Mutex<Option<WebServerHandle>>;

pub fn restart_web_server(app: &AppHandle) {
    let managed = app.state::<ManagedWeb>();
    let mut guard = managed.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(old) = guard.take() {
        old.shutdown();
    }
    *guard = spawn_web_server(app.clone());
}

impl WebServerHandle {
    /// Signal shutdown and wait a bounded time for the server thread to exit.
    /// Any active WebSocket connections are closed by the shutdown broadcast.
    pub fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(true);
        }
        if let Some(done) = self.done.take() {
            let _ = done.recv_timeout(SHUTDOWN_WAIT);
        }
    }
}

impl Drop for WebServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(true);
        }
    }
}

pub fn spawn_web_server(app: AppHandle) -> Option<WebServerHandle> {
    let (enabled, port, remote) = {
        let state = app.state::<AppState>();
        let settings = state.settings.lock_ok();
        // A stored remote URL that no longer parses is ignored (fail closed):
        // only local origins are accepted until the user saves a valid one.
        let remote = match RemoteWebOrigin::parse(&settings.remote_web_url) {
            Ok(remote) => remote,
            Err(error) => {
                eprintln!("pastepigeon: ignoring saved remote web URL: {error}");
                None
            }
        };
        (settings.web_enabled, settings.web_port, remote)
    };
    if !enabled || port == 0 {
        set_web_state(&app, WebListenState::default());
        return None;
    }

    let std_listener = match StdTcpListener::bind(("0.0.0.0", port)) {
        Ok(l) => l,
        Err(error) => {
            set_web_state(
                &app,
                WebListenState {
                    local_addr: None,
                    url: None,
                    urls: Vec::new(),
                    error: Some(format!(
                        "Could not serve the web client on port {port} ({error})."
                    )),
                },
            );
            return None;
        }
    };
    let local_addr = std_listener.local_addr().ok();
    let urls: Vec<String> = local_addr
        .map(|addr| {
            crate::net::lan_addrs(addr.port())
                .into_iter()
                .map(|candidate| format!("http://{candidate}/"))
                .collect()
        })
        .unwrap_or_default();
    let url = urls.first().cloned();
    set_web_state(
        &app,
        WebListenState {
            local_addr,
            url,
            urls,
            error: None,
        },
    );

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let bridge_app = app.clone();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        let Ok(runtime) = runtime else {
            let error = "web runtime failed to start".to_string();
            set_web_state(
                &app,
                WebListenState {
                    local_addr: None,
                    url: None,
                    urls: Vec::new(),
                    error: Some(error),
                },
            );
            let _ = done_tx.send(());
            return;
        };
        runtime.block_on(async move {
            std_listener.set_nonblocking(true).ok();
            let listener = match tokio::net::TcpListener::from_std(std_listener) {
                Ok(l) => l,
                Err(e) => {
                    set_web_state(
                        &app,
                        WebListenState {
                            local_addr: None,
                            url: None,
                            urls: Vec::new(),
                            error: Some(format!("web listener failed: {e}")),
                        },
                    );
                    return;
                }
            };
            let bound_port = listener
                .local_addr()
                .map(|addr| addr.port())
                .unwrap_or(port);
            let ctx = WebCtx {
                incoming: Arc::new(move |stream| {
                    crate::net::handle_incoming(bridge_app.clone(), stream)
                }),
                limit: Arc::new(Semaphore::new(MAX_BRIDGE_CONNECTIONS)),
                active: Arc::new(AtomicUsize::new(0)),
                rate: Arc::new(RateLimiter::new(WS_RATE_LIMIT, WS_RATE_WINDOW)),
                shutdown: shutdown_rx.clone(),
                port: bound_port,
                remote,
            };
            let mut graceful_rx = shutdown_rx;
            let graceful = async move {
                wait_for_shutdown(&mut graceful_rx).await;
            };
            let router = build_router(ctx);
            let service = router.into_make_service_with_connect_info::<SocketAddr>();
            let _ = axum::serve(listener, service)
                .with_graceful_shutdown(graceful)
                .await;
        });
        let _ = done_tx.send(());
    });
    // The thread is detached; `done_rx` lets `shutdown` wait with a timeout.
    drop(thread);

    Some(WebServerHandle {
        shutdown: Some(shutdown_tx),
        done: Some(done_rx),
    })
}

fn build_router(ctx: WebCtx) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/index.html", get(index))
        .route("/app.js", get(app_js))
        .route("/app.css", get(app_css))
        .route("/ws", get(ws_upgrade))
        .with_state(ctx)
}

fn set_web_state(app: &AppHandle, value: WebListenState) {
    let state = app.state::<AppState>();
    *state.web.lock_ok() = value;
}

/// Resolve when the shutdown watch becomes `true` (or its sender is dropped).
async fn wait_for_shutdown(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    loop {
        if rx.changed().await.is_err() {
            return;
        }
        if *rx.borrow() {
            return;
        }
    }
}

fn security_headers() -> [(header::HeaderName, HeaderValue); 7] {
    [
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
        (header::REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; object-src 'none'; connect-src 'self' ws: wss:; img-src 'self' data: blob:; style-src 'self'; script-src 'self'",
            ),
        ),
        (
            header::HeaderName::from_static("cross-origin-opener-policy"),
            HeaderValue::from_static("same-origin"),
        ),
        (
            header::HeaderName::from_static("cross-origin-resource-policy"),
            HeaderValue::from_static("same-origin"),
        ),
    ]
}

fn asset_response(content_type: &'static str, body: &'static [u8]) -> Response {
    let mut resp = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
        body,
    )
        .into_response();
    for (key, value) in security_headers() {
        resp.headers_mut().insert(key, value);
    }
    resp
}

async fn index() -> Response {
    asset_response("text/html; charset=utf-8", INDEX_HTML)
}
async fn app_js() -> Response {
    asset_response("text/javascript; charset=utf-8", APP_JS)
}
async fn app_css() -> Response {
    asset_response("text/css; charset=utf-8", APP_CSS)
}

/// Parse a `Host` authority or the authority part of an `Origin` header.
/// Only IP literals and `localhost` are accepted, on exactly `expected_port`.
/// Returns a normalized `host:port` string for comparison.
fn parse_local_authority(value: &str, expected_port: u16) -> Option<String> {
    if value.is_empty()
        || value.len() > 96
        || value
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#' | '@' | ','))
    {
        return None;
    }
    if let Some(rest) = value.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        let port_part = rest[end + 1..].strip_prefix(':')?;
        let parsed_port: u16 = port_part.parse().ok()?;
        if parsed_port != expected_port {
            return None;
        }
        let ipv6: Ipv6Addr = host.parse().ok()?;
        return Some(format!("[{ipv6}]:{parsed_port}"));
    }
    let (host, port_part) = value.rsplit_once(':')?;
    if host.is_empty() || host.contains(':') || host.contains('[') || host.contains(']') {
        return None;
    }
    let parsed_port: u16 = port_part.parse().ok()?;
    if parsed_port != expected_port {
        return None;
    }
    if host.eq_ignore_ascii_case("localhost") {
        return Some(format!("localhost:{parsed_port}"));
    }
    let ipv4: Ipv4Addr = host.parse().ok()?;
    Some(format!("{ipv4}:{parsed_port}"))
}

/// Validate the `Host` header and, when present, the `Origin` header for the
/// WebSocket endpoint. Browsers always send `Origin`; non-browser clients may
/// omit it, but `Host` must still match an allowed origin.
///
/// Two origins are accepted, never a mix of the two:
/// - the PC's own LAN/loopback address on the bound port over `http://`;
/// - the single configured remote web origin (for VPN/tunnel access) with its
///   own scheme, host and effective port.
fn ws_headers_allowed(headers: &HeaderMap, port: u16, remote: Option<&RemoteWebOrigin>) -> bool {
    let hosts: Vec<&HeaderValue> = headers.get_all(header::HOST).iter().collect();
    if hosts.len() != 1 {
        return false;
    }
    let Ok(host_value) = hosts[0].to_str() else {
        return false;
    };
    let local_host = parse_local_authority(host_value, port);
    let remote_host = remote.is_some_and(|origin| origin.authority_matches(host_value));
    if local_host.is_none() && !remote_host {
        return false;
    }

    let origins: Vec<&HeaderValue> = headers.get_all(header::ORIGIN).iter().collect();
    match origins.len() {
        0 => true,
        1 => {
            let Ok(origin) = origins[0].to_str() else {
                return false;
            };
            let local_ok = local_host.as_ref().is_some_and(|expected| {
                origin.len() >= 7
                    && origin.as_bytes()[..7].eq_ignore_ascii_case(b"http://")
                    && parse_local_authority(&origin[7..], port).as_ref() == Some(expected)
            });
            let remote_ok =
                remote.is_some_and(|remote| remote_host && remote.origin_matches(origin));
            local_ok || remote_ok
        }
        _ => false,
    }
}

async fn ws_upgrade(
    State(ctx): State<WebCtx>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    // Validate headers before running the WebSocket extractor so foreign
    // origins and DNS-rebinding hosts are always rejected with 403.
    if !ws_headers_allowed(request.headers(), ctx.port, ctx.remote.as_ref()) {
        return (StatusCode::FORBIDDEN, "origin or host not allowed").into_response();
    }
    if !ctx.rate.allow(peer.ip()) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "too many connection attempts",
        )
            .into_response();
    }
    let permit = match ctx.limit.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            return (StatusCode::SERVICE_UNAVAILABLE, "too many web connections").into_response()
        }
    };
    let (mut parts, _body) = request.into_parts();
    let ws = match WebSocketUpgrade::from_request_parts(&mut parts, &ctx).await {
        Ok(ws) => ws,
        Err(rejection) => return rejection.into_response(),
    };
    let upgrade_ctx = ctx.clone();
    ws.max_message_size(MAX_WS_MESSAGE)
        .max_frame_size(MAX_WS_MESSAGE)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            upgrade_ctx.active.fetch_add(1, Ordering::SeqCst);
            if let Err(error) = handle_ws(socket, upgrade_ctx.clone()).await {
                eprintln!("pastepigeon web bridge: {error}");
            }
            upgrade_ctx.active.fetch_sub(1, Ordering::SeqCst);
        })
}

async fn handle_ws(socket: WebSocket, ctx: WebCtx) -> Result<(), String> {
    // Create a loopback TCP pair: one end goes to the existing Noise/TCP handler.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("bridge bind: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("bridge addr: {e}"))?;
    let incoming = ctx.incoming.clone();
    let accept_task = tokio::spawn(async move {
        let (stream, _) = listener
            .accept()
            .await
            .map_err(|e| format!("bridge accept: {e}"))?;
        let std_stream = stream
            .into_std()
            .map_err(|e| format!("bridge into_std: {e}"))?;
        let _ = std_stream.set_nonblocking(false);
        let _ = std_stream.set_nodelay(true);
        std::thread::spawn(move || incoming(std_stream));
        Ok::<(), String>(())
    });
    let tcp = TokioTcpStream::connect(addr)
        .await
        .map_err(|e| format!("bridge connect: {e}"))?;
    let _ = tcp.set_nodelay(true);
    accept_task
        .await
        .map_err(|e| format!("bridge join: {e}"))??;

    let (mut ws_tx, mut ws_rx) = socket.split();
    let (mut tcp_read, mut tcp_write) = tcp.into_split();

    let mut ws_to_tcp = tokio::spawn(async move {
        while let Some(msg) = ws_rx.next().await {
            let msg = match msg {
                Ok(m) => m,
                Err(_) => return,
            };
            match msg {
                Message::Binary(data) => {
                    if data.len() > MAX_WS_MESSAGE {
                        return;
                    }
                    if tcp_write.write_all(&data).await.is_err() {
                        return;
                    }
                }
                Message::Close(_) => return,
                Message::Ping(_) | Message::Pong(_) => {}
                Message::Text(_) => return,
            }
        }
    });

    let mut tcp_to_ws = tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = match tcp_read.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            if ws_tx
                .send(Message::Binary(buf[..n].to_vec().into()))
                .await
                .is_err()
            {
                return;
            }
        }
    });

    let mut shutdown = ctx.shutdown.clone();
    tokio::select! {
        _ = &mut ws_to_tcp => {}
        _ = &mut tcp_to_ws => {}
        _ = wait_for_shutdown(&mut shutdown) => {}
    }
    // Abort both pumps and wait for them so the WebSocket halves are dropped
    // before returning; otherwise a connected client could linger after
    // shutdown.
    ws_to_tcp.abort();
    tcp_to_ws.abort();
    let _ = ws_to_tcp.await;
    let _ = tcp_to_ws.await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Method;
    use std::io::{Read as _, Write as _};
    use tower::ServiceExt;

    fn test_ctx(
        port: u16,
        incoming: IncomingHandler,
        remote: Option<RemoteWebOrigin>,
    ) -> (WebCtx, watch::Sender<bool>) {
        let (tx, rx) = watch::channel(false);
        (
            WebCtx {
                incoming,
                limit: Arc::new(Semaphore::new(MAX_BRIDGE_CONNECTIONS)),
                active: Arc::new(AtomicUsize::new(0)),
                rate: Arc::new(RateLimiter::new(WS_RATE_LIMIT, WS_RATE_WINDOW)),
                shutdown: rx,
                port,
                remote,
            },
            tx,
        )
    }

    fn echo_handler() -> IncomingHandler {
        Arc::new(|mut stream: std::net::TcpStream| {
            let mut buf = [0u8; 4096];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if stream.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                }
            }
        })
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn accepts_matching_local_origin_and_rejects_foreign_ones() {
        let port = 47825;
        assert!(ws_headers_allowed(
            &headers(&[
                ("host", "192.168.1.5:47825"),
                ("origin", "http://192.168.1.5:47825")
            ]),
            port,
            None
        ));
        assert!(ws_headers_allowed(
            &headers(&[
                ("host", "localhost:47825"),
                ("origin", "http://LOCALHOST:47825")
            ]),
            port,
            None
        ));
        assert!(ws_headers_allowed(
            &headers(&[
                ("host", "[fe80::1]:47825"),
                ("origin", "http://[fe80::1]:47825")
            ]),
            port,
            None
        ));
        // Non-browser clients may omit Origin, but Host must still be local.
        assert!(ws_headers_allowed(
            &headers(&[("host", "10.0.0.7:47825")]),
            port,
            None
        ));

        let bad = [
            vec![
                ("host", "192.168.1.5:47825"),
                ("origin", "http://evil.example"),
            ],
            vec![
                ("host", "192.168.1.5:47825"),
                ("origin", "http://192.168.1.5:47826"),
            ],
            vec![
                ("host", "192.168.1.5:47825"),
                ("origin", "https://192.168.1.5:47825"),
            ],
            vec![("host", "192.168.1.5:47825"), ("origin", "null")],
            vec![("host", "evil.example:47825")],
            vec![
                ("host", "evil.example:47825"),
                ("origin", "http://evil.example:47825"),
            ],
            vec![
                ("host", "192.168.1.5:47825"),
                ("origin", "http://192.168.1.6:47825"),
            ],
            vec![("host", "192.168.1.5")],
            vec![("host", "127.0.0.1:47825/path")],
            vec![("origin", "http://127.0.0.1:47825")],
            vec![
                ("host", "192.168.1.5:47825"),
                ("origin", "http://192.168.1.5:47825"),
                ("origin", "http://evil.example"),
            ],
        ];
        for case in bad {
            assert!(
                !ws_headers_allowed(&headers(&case), port, None),
                "should have rejected {case:?}"
            );
        }
    }

    #[test]
    fn remote_web_origin_parses_and_canonicalizes() {
        assert_eq!(RemoteWebOrigin::parse("").unwrap(), None);
        assert_eq!(RemoteWebOrigin::parse("   ").unwrap(), None);

        let https = RemoteWebOrigin::parse("  HTTPS://My-PC.Example.COM./  ")
            .unwrap()
            .unwrap();
        assert_eq!(https.scheme, "https");
        assert_eq!(https.host, "my-pc.example.com");
        assert_eq!(https.port, 443);
        assert_eq!(https.canonical(), "https://my-pc.example.com");

        let explicit = RemoteWebOrigin::parse("https://my-pc.example.com:8443/")
            .unwrap()
            .unwrap();
        assert_eq!(explicit.canonical(), "https://my-pc.example.com:8443");
        let default_explicit = RemoteWebOrigin::parse("https://my-pc.example.com:443")
            .unwrap()
            .unwrap();
        assert_eq!(default_explicit, https);

        let http = RemoteWebOrigin::parse("http://100.64.0.7:47825")
            .unwrap()
            .unwrap();
        assert_eq!(http.canonical(), "http://100.64.0.7:47825");
        let http_default = RemoteWebOrigin::parse("http://100.64.0.7:80")
            .unwrap()
            .unwrap();
        assert_eq!(http_default.canonical(), "http://100.64.0.7");

        let v6 = RemoteWebOrigin::parse("https://[FD00:0::1]:9443/")
            .unwrap()
            .unwrap();
        assert_eq!(v6.host, "fd00::1");
        assert_eq!(v6.port, 9443);
        assert_eq!(v6.canonical(), "https://[fd00::1]:9443");
        let v6_default = RemoteWebOrigin::parse("https://[fd00::1]")
            .unwrap()
            .unwrap();
        assert_eq!(v6_default.canonical(), "https://[fd00::1]");

        for bad in [
            "ftp://example.com",
            "example.com",
            "https://",
            "http:///path",
            "https://example.com/path",
            "https://example.com//",
            "https://example.com?x=1",
            "https://example.com#frag",
            "https://user@example.com",
            "https://example.com:0",
            "https://example.com:70000",
            "https://example.com:",
            "https://exa mple.com",
            "https://-bad.example",
            "https://[fd00::1",
            "https://fd00::1",
            "https://[not-v6]:443",
            "https://999.1.1.1",
        ] {
            assert!(
                RemoteWebOrigin::parse(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn remote_origin_is_allowed_without_mixing_local_and_remote() {
        let port = 47825;
        let remote = RemoteWebOrigin::parse("https://pc.example.com").unwrap();
        let remote_ref = remote.as_ref();

        // Remote host with matching browser Origin, default HTTPS port omitted.
        assert!(ws_headers_allowed(
            &headers(&[
                ("host", "pc.example.com"),
                ("origin", "https://pc.example.com"),
            ]),
            port,
            remote_ref
        ));
        // Explicit default port and case-insensitive scheme/host still match.
        assert!(ws_headers_allowed(
            &headers(&[
                ("host", "PC.Example.COM:443"),
                ("origin", "HTTPS://pc.example.com:443"),
            ]),
            port,
            remote_ref
        ));
        // Non-browser clients may omit Origin when Host matches the remote origin.
        assert!(ws_headers_allowed(
            &headers(&[("host", "pc.example.com")]),
            port,
            remote_ref
        ));
        // The LAN origin keeps working while a remote URL is configured.
        assert!(ws_headers_allowed(
            &headers(&[
                ("host", "192.168.1.5:47825"),
                ("origin", "http://192.168.1.5:47825"),
            ]),
            port,
            remote_ref
        ));

        // Remote host without a configured remote URL is rejected.
        assert!(!ws_headers_allowed(
            &headers(&[
                ("host", "pc.example.com"),
                ("origin", "https://pc.example.com"),
            ]),
            port,
            None
        ));

        for case in [
            // Scheme and port must match the configured remote origin.
            vec![
                ("host", "pc.example.com"),
                ("origin", "http://pc.example.com"),
            ],
            vec![
                ("host", "pc.example.com:47825"),
                ("origin", "https://pc.example.com:47825"),
            ],
            vec![
                ("host", "pc.example.com"),
                ("origin", "https://pc.example.com:8443"),
            ],
            // Mixed local/remote combinations are rejected.
            vec![
                ("host", "pc.example.com"),
                ("origin", "http://192.168.1.5:47825"),
            ],
            vec![
                ("host", "192.168.1.5:47825"),
                ("origin", "https://pc.example.com"),
            ],
            // Other remote-looking hosts are rejected.
            vec![
                ("host", "evil.example.com"),
                ("origin", "https://evil.example.com"),
            ],
            vec![
                ("host", "sub.pc.example.com"),
                ("origin", "https://sub.pc.example.com"),
            ],
            vec![("host", "pc.example.com"), ("origin", "null")],
            // LAN origin with an explicit default port mismatch stays rejected.
            vec![
                ("host", "192.168.1.5:47825"),
                ("origin", "http://192.168.1.5"),
            ],
        ] {
            assert!(
                !ws_headers_allowed(&headers(&case), port, remote_ref),
                "should have rejected {case:?}"
            );
        }

        // Non-default remote port: host and origin must carry the same port.
        let custom = RemoteWebOrigin::parse("http://100.64.0.7:47825").unwrap();
        assert!(ws_headers_allowed(
            &headers(&[
                ("host", "100.64.0.7:47825"),
                ("origin", "http://100.64.0.7:47825"),
            ]),
            port,
            custom.as_ref()
        ));
        assert!(!ws_headers_allowed(
            &headers(&[("host", "100.64.0.7"), ("origin", "http://100.64.0.7"),]),
            port,
            custom.as_ref()
        ));
        assert!(!ws_headers_allowed(
            &headers(&[
                ("host", "100.64.0.7:47825"),
                ("origin", "https://100.64.0.7:47825"),
            ]),
            port,
            custom.as_ref()
        ));
    }

    #[tokio::test]
    async fn serves_embedded_assets_with_security_headers() {
        let (ctx, _shutdown) = test_ctx(47825, echo_handler(), None);
        let router = build_router(ctx);

        let cases = [
            ("/", "text/html; charset=utf-8", INDEX_HTML),
            ("/index.html", "text/html; charset=utf-8", INDEX_HTML),
            ("/app.js", "text/javascript; charset=utf-8", APP_JS),
            ("/app.css", "text/css; charset=utf-8", APP_CSS),
        ];
        for (path, content_type, expected_body) in cases {
            let request = Request::builder()
                .method(Method::GET)
                .uri(path)
                .body(Body::empty())
                .unwrap();
            let response = router.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            let response_headers = response.headers();
            assert_eq!(
                response_headers.get(header::CONTENT_TYPE).unwrap(),
                content_type,
                "{path}"
            );
            assert_eq!(
                response_headers.get(header::CACHE_CONTROL).unwrap(),
                "no-store",
                "{path}"
            );
            assert_eq!(
                response_headers
                    .get(header::X_CONTENT_TYPE_OPTIONS)
                    .unwrap(),
                "nosniff"
            );
            assert_eq!(
                response_headers.get(header::X_FRAME_OPTIONS).unwrap(),
                "DENY"
            );
            assert_eq!(
                response_headers.get(header::REFERRER_POLICY).unwrap(),
                "no-referrer"
            );
            let csp = response_headers
                .get(header::CONTENT_SECURITY_POLICY)
                .unwrap()
                .to_str()
                .unwrap();
            assert!(csp.contains("default-src 'self'"));
            assert!(csp.contains("connect-src 'self' ws: wss:"));
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert_eq!(body.as_ref(), expected_body, "{path}");
        }

        let missing = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/does-not-exist")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        let post = router
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(post.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    fn ws_upgrade_request(host: &str, origin: Option<&str>, peer: SocketAddr) -> Request<Body> {
        let mut builder = Request::builder()
            .method(Method::GET)
            .uri("/ws")
            .header("host", host)
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==");
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        let mut request = builder.body(Body::empty()).unwrap();
        request.extensions_mut().insert(ConnectInfo(peer));
        request
    }

    #[tokio::test]
    async fn ws_route_accepts_configured_remote_origin_only() {
        let remote = RemoteWebOrigin::parse("https://pc.example.com").unwrap();
        let (ctx, _shutdown) = test_ctx(47825, echo_handler(), remote);
        let router = build_router(ctx);
        let peer: SocketAddr = "203.0.113.9:54321".parse().unwrap();

        // Allowed header pairs pass the header gate and reach the WebSocket
        // extractor (`oneshot` has no real `OnUpgrade`, so it answers 426).
        let allowed = router
            .clone()
            .oneshot(ws_upgrade_request(
                "pc.example.com",
                Some("https://pc.example.com"),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(allowed.status(), StatusCode::UPGRADE_REQUIRED);
        let without_origin = router
            .clone()
            .oneshot(ws_upgrade_request("pc.example.com", None, peer))
            .await
            .unwrap();
        assert_eq!(without_origin.status(), StatusCode::UPGRADE_REQUIRED);

        for (host, origin) in [
            ("pc.example.com", Some("http://pc.example.com")),
            ("192.168.1.5:47825", Some("https://pc.example.com")),
            ("pc.example.com", Some("http://192.168.1.5:47825")),
            ("evil.example.com", Some("https://evil.example.com")),
        ] {
            let rejected = router
                .clone()
                .oneshot(ws_upgrade_request(host, origin, peer))
                .await
                .unwrap();
            assert_eq!(
                rejected.status(),
                StatusCode::FORBIDDEN,
                "{host} / {origin:?}"
            );
        }
    }

    #[tokio::test]
    async fn ws_route_rejects_bad_origin_bad_host_and_rate_limits() {
        let (ctx, _shutdown) = test_ctx(47825, echo_handler(), None);
        let router = build_router(ctx);
        let peer: SocketAddr = "192.168.1.50:54321".parse().unwrap();

        let foreign = router
            .clone()
            .oneshot(ws_upgrade_request(
                "192.168.1.5:47825",
                Some("http://evil.example"),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(foreign.status(), StatusCode::FORBIDDEN);

        let rebinding = router
            .clone()
            .oneshot(ws_upgrade_request("evil.example:47825", None, peer))
            .await
            .unwrap();
        assert_eq!(rebinding.status(), StatusCode::FORBIDDEN);

        // Repeated attempts from one IP are throttled before reaching the
        // WebSocket upgrade machinery. `oneshot` has no real `OnUpgrade`, so
        // allowed attempts fail inside the extractor with 426; once the
        // per-IP limit is reached the handler answers 429.
        let statuses: Vec<StatusCode> = {
            let mut statuses = Vec::new();
            for _ in 0..(WS_RATE_LIMIT + 2) {
                let request =
                    ws_upgrade_request("192.168.1.5:47825", Some("http://192.168.1.5:47825"), peer);
                let response = router.clone().oneshot(request).await.unwrap();
                statuses.push(response.status());
            }
            statuses
        };
        let throttled = statuses
            .iter()
            .filter(|status| **status == StatusCode::TOO_MANY_REQUESTS)
            .count();
        assert_eq!(throttled, 2, "statuses: {statuses:?}");
        assert_eq!(statuses[0], StatusCode::UPGRADE_REQUIRED);
        assert_eq!(*statuses.last().unwrap(), StatusCode::TOO_MANY_REQUESTS);

        // Another source address is unaffected by the first IP's bucket.
        let other_peer: SocketAddr = "192.168.1.51:54321".parse().unwrap();
        let other = router
            .oneshot(ws_upgrade_request(
                "192.168.1.5:47825",
                Some("http://192.168.1.5:47825"),
                other_peer,
            ))
            .await
            .unwrap();
        assert_eq!(other.status(), StatusCode::UPGRADE_REQUIRED);
    }

    /// Minimal raw WebSocket client used to prove the real bridge path
    /// (HTTP upgrade -> loopback bridge -> incoming handler -> binary frames).
    async fn open_ws(port: u16, origin: Option<&str>) -> (TokioTcpStream, String) {
        let mut stream = TokioTcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let origin_header = origin
            .map(|value| format!("Origin: {value}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{origin_header}\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        while !buffer.ends_with(b"\r\n\r\n") && buffer.len() < 8192 {
            stream.read_exact(&mut byte).await.unwrap();
            buffer.push(byte[0]);
        }
        let response = String::from_utf8_lossy(&buffer).into_owned();
        (stream, response)
    }

    fn masked_binary_frame(payload: &[u8]) -> Vec<u8> {
        let mask = [0x37u8, 0xfa, 0x21, 0x3d];
        let mut frame = vec![0x82u8];
        assert!(payload.len() < 126);
        frame.push(0x80 | payload.len() as u8);
        frame.extend_from_slice(&mask);
        frame.extend(
            payload
                .iter()
                .enumerate()
                .map(|(index, byte)| byte ^ mask[index % 4]),
        );
        frame
    }

    async fn read_binary_frame(stream: &mut TokioTcpStream) -> Vec<u8> {
        let mut head = [0u8; 2];
        stream.read_exact(&mut head).await.unwrap();
        assert_eq!(head[0] & 0x0f, 0x2, "expected a binary frame");
        let mut length = (head[1] & 0x7f) as usize;
        if length == 126 {
            let mut bytes = [0u8; 2];
            stream.read_exact(&mut bytes).await.unwrap();
            length = u16::from_be_bytes(bytes) as usize;
        } else if length == 127 {
            let mut bytes = [0u8; 8];
            stream.read_exact(&mut bytes).await.unwrap();
            length = u64::from_be_bytes(bytes) as usize;
        }
        let mut payload = vec![0u8; length];
        stream.read_exact(&mut payload).await.unwrap();
        payload
    }

    #[tokio::test]
    async fn websocket_bridge_pumps_binary_frames_and_shutdown_closes_active_connections() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ctx, shutdown_tx) = test_ctx(port, echo_handler(), None);
        let server_ctx = ctx.clone();
        let mut serve_rx = ctx.shutdown.clone();
        let server = tokio::spawn(async move {
            let service =
                build_router(server_ctx).into_make_service_with_connect_info::<SocketAddr>();
            axum::serve(listener, service)
                .with_graceful_shutdown(async move {
                    wait_for_shutdown(&mut serve_rx).await;
                })
                .await
                .unwrap();
        });

        // A foreign Origin is rejected with 403 over the real HTTP server.
        let (_rejected, response) = open_ws(port, Some("http://evil.example")).await;
        assert!(response.starts_with("HTTP/1.1 403"), "{response}");

        let (mut client, response) = open_ws(port, Some(&format!("http://127.0.0.1:{port}"))).await;
        assert!(response.starts_with("HTTP/1.1 101"), "{response}");

        client
            .write_all(&masked_binary_frame(b"hello bridge"))
            .await
            .unwrap();
        let echoed = tokio::time::timeout(Duration::from_secs(2), read_binary_frame(&mut client))
            .await
            .expect("bridge did not answer in time");
        assert_eq!(echoed, b"hello bridge");

        // Text frames are not part of the protocol and close the bridge.
        let mask = [1u8, 2, 3, 4];
        let mut text_frame = vec![0x81, 0x80 | 4];
        text_frame.extend_from_slice(&mask);
        text_frame.extend(b"ping".iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        client.write_all(&text_frame).await.unwrap();
        let mut scratch = [0u8; 16];
        let read = tokio::time::timeout(Duration::from_secs(2), client.read(&mut scratch)).await;
        assert!(
            matches!(read, Ok(Ok(0)) | Ok(Err(_))),
            "text frame should close the bridge"
        );

        // Open another live connection, then shut down while it is connected.
        let (mut live, response) = open_ws(port, None).await;
        assert!(response.starts_with("HTTP/1.1 101"), "{response}");
        live.write_all(&masked_binary_frame(b"still here"))
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), read_binary_frame(&mut live))
                .await
                .unwrap(),
            b"still here"
        );

        let _ = shutdown_tx.send(true);
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .expect("server did not stop while a WebSocket was connected")
            .unwrap();
        let mut scratch = [0u8; 64];
        let closed = tokio::time::timeout(Duration::from_secs(2), live.read(&mut scratch)).await;
        assert!(
            matches!(closed, Ok(Ok(0)) | Ok(Err(_))),
            "active WebSocket should close on shutdown"
        );
    }
}
