//! LAN HTTP server for the phone web client plus the WebSocket bridge that
//! tunnels binary WebSocket frames to the existing loopback Noise/TCP handler.
//!
//! Hardening:
//! - static assets only, embedded at compile time, with CSP and `no-store`;
//! - `/ws` rejects foreign `Origin` headers and non-IP/non-localhost `Host`
//!   headers (cross-site WebSocket and DNS-rebinding protection);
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

#[derive(Clone)]
struct WebCtx {
    incoming: IncomingHandler,
    limit: Arc<Semaphore>,
    active: Arc<AtomicUsize>,
    rate: Arc<RateLimiter>,
    shutdown: watch::Receiver<bool>,
    /// TCP port the web server is bound to, used to validate Host/Origin.
    port: u16,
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
    let (enabled, port) = {
        let state = app.state::<AppState>();
        let settings = state.settings.lock_ok();
        (settings.web_enabled, settings.web_port)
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
                "default-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; object-src 'none'; connect-src 'self' ws:; img-src 'self' data: blob:; style-src 'self'; script-src 'self'",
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
/// omit it, but `Host` is still required to be a local IP or localhost.
fn ws_headers_allowed(headers: &HeaderMap, port: u16) -> bool {
    let hosts: Vec<&HeaderValue> = headers.get_all(header::HOST).iter().collect();
    if hosts.len() != 1 {
        return false;
    }
    let Ok(host_value) = hosts[0].to_str() else {
        return false;
    };
    let Some(normalized_host) = parse_local_authority(host_value, port) else {
        return false;
    };

    let origins: Vec<&HeaderValue> = headers.get_all(header::ORIGIN).iter().collect();
    match origins.len() {
        0 => true,
        1 => {
            let Ok(origin) = origins[0].to_str() else {
                return false;
            };
            let bytes = origin.as_bytes();
            let is_http = bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://");
            if !is_http {
                return false;
            }
            let Some(normalized_origin) = parse_local_authority(&origin[7..], port) else {
                return false;
            };
            normalized_origin == normalized_host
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
    if !ws_headers_allowed(request.headers(), ctx.port) {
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

    fn test_ctx(port: u16, incoming: IncomingHandler) -> (WebCtx, watch::Sender<bool>) {
        let (tx, rx) = watch::channel(false);
        (
            WebCtx {
                incoming,
                limit: Arc::new(Semaphore::new(MAX_BRIDGE_CONNECTIONS)),
                active: Arc::new(AtomicUsize::new(0)),
                rate: Arc::new(RateLimiter::new(WS_RATE_LIMIT, WS_RATE_WINDOW)),
                shutdown: rx,
                port,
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
            port
        ));
        assert!(ws_headers_allowed(
            &headers(&[
                ("host", "localhost:47825"),
                ("origin", "http://LOCALHOST:47825")
            ]),
            port
        ));
        assert!(ws_headers_allowed(
            &headers(&[
                ("host", "[fe80::1]:47825"),
                ("origin", "http://[fe80::1]:47825")
            ]),
            port
        ));
        // Non-browser clients may omit Origin, but Host must still be local.
        assert!(ws_headers_allowed(
            &headers(&[("host", "10.0.0.7:47825")]),
            port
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
                !ws_headers_allowed(&headers(&case), port),
                "should have rejected {case:?}"
            );
        }
    }

    #[tokio::test]
    async fn serves_embedded_assets_with_security_headers() {
        let (ctx, _shutdown) = test_ctx(47825, echo_handler());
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
            assert!(response_headers
                .get(header::CONTENT_SECURITY_POLICY)
                .unwrap()
                .to_str()
                .unwrap()
                .contains("default-src 'self'"));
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
    async fn ws_route_rejects_bad_origin_bad_host_and_rate_limits() {
        let (ctx, _shutdown) = test_ctx(47825, echo_handler());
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
        let (ctx, shutdown_tx) = test_ctx(port, echo_handler());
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
