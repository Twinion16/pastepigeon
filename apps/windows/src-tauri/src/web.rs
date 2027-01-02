use std::net::TcpListener as StdTcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream as TokioTcpStream;
use tokio::sync::{oneshot, Semaphore};

use crate::state::{AppState, LockExt, WebListenState};

const INDEX_HTML: &[u8] = include_bytes!("../../../../apps/web/dist/index.html");
const APP_JS: &[u8] = include_bytes!("../../../../apps/web/dist/app.js");
const APP_CSS: &[u8] = include_bytes!("../../../../apps/web/dist/app.css");
const MAX_WS_MESSAGE: usize = 256 * 1024;
const MAX_BRIDGE_CONNECTIONS: usize = 16;

#[derive(Clone)]
struct WebCtx {
    app: AppHandle,
    limit: Arc<Semaphore>,
    active: Arc<AtomicUsize>,
}

pub struct WebServerHandle {
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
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
    pub fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for WebServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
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
                    error: Some(format!("Could not serve the web client on port {port} ({error}).")),
                },
            );
            return None;
        }
    };
    let local_addr = std_listener.local_addr().ok();
    let url = local_addr.map(|a| format!("http://{}/", crate::net::advertised_addr(a.port())));
    set_web_state(
        &app,
        WebListenState {
            local_addr,
            url,
            error: None,
        },
    );

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        let rt = match rt {
            Ok(rt) => rt,
            Err(e) => {
                set_web_state(&app, WebListenState { local_addr: None, url: None, error: Some(format!("web runtime failed: {e}")) });
                return;
            }
        };
        rt.block_on(async move {
            std_listener.set_nonblocking(true).ok();
            let listener = match tokio::net::TcpListener::from_std(std_listener) {
                Ok(l) => l,
                Err(e) => {
                    set_web_state(&app, WebListenState { local_addr: None, url: None, error: Some(format!("web listener failed: {e}")) });
                    return;
                }
            };
            let ctx = WebCtx { app: app.clone(), limit: Arc::new(Semaphore::new(MAX_BRIDGE_CONNECTIONS)), active: Arc::new(AtomicUsize::new(0)) };
            let router = Router::new()
                .route("/", get(index))
                .route("/index.html", get(index))
                .route("/app.js", get(app_js))
                .route("/app.css", get(app_css))
                .route("/ws", get(ws_upgrade))
                .with_state(ctx);
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async move { let _ = shutdown_rx.await; })
                .await;
        });
    });

    Some(WebServerHandle { shutdown: Some(shutdown_tx), thread: Some(thread) })
}

fn set_web_state(app: &AppHandle, value: WebListenState) {
    let state = app.state::<AppState>();
    *state.web.lock_ok() = value;
}

fn security_headers() -> [(header::HeaderName, HeaderValue); 5] {
    [
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY")),
        (header::REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
        (header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; object-src 'none'; connect-src 'self' ws:; img-src 'self' data: blob:; style-src 'self'; script-src 'self'")),
    ]
}

fn asset_response(content_type: &'static str, body: &'static [u8]) -> Response {
    let mut resp = (StatusCode::OK, [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))], body).into_response();
    for (k, v) in security_headers() { resp.headers_mut().insert(k, v); }
    resp
}

async fn index() -> Response { asset_response("text/html; charset=utf-8", INDEX_HTML) }
async fn app_js() -> Response { asset_response("text/javascript; charset=utf-8", APP_JS) }
async fn app_css() -> Response { asset_response("text/css; charset=utf-8", APP_CSS) }

async fn ws_upgrade(ws: WebSocketUpgrade, State(ctx): State<WebCtx>) -> Response {
    let permit = match ctx.limit.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return (StatusCode::SERVICE_UNAVAILABLE, "too many web connections").into_response(),
    };
    ws.max_message_size(MAX_WS_MESSAGE)
        .max_frame_size(MAX_WS_MESSAGE)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            ctx.active.fetch_add(1, Ordering::SeqCst);
            let res = handle_ws(socket, ctx.app.clone()).await;
            ctx.active.fetch_sub(1, Ordering::SeqCst);
            if let Err(e) = res {
                eprintln!("pastepigeon web bridge: {e}");
            }
        })
}

async fn handle_ws(socket: WebSocket, app: AppHandle) -> Result<(), String> {
    // Create a loopback TCP pair: one end goes to the existing Noise/TCP handler.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("bridge bind: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("bridge addr: {e}"))?;
    let app2 = app.clone();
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
        std::thread::spawn(move || crate::net::handle_incoming(app2, std_stream));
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

    let ws_to_tcp = tokio::spawn(async move {
        while let Some(msg) = ws_rx.next().await {
            let msg = match msg { Ok(m) => m, Err(_) => return };
            match msg {
                Message::Binary(data) => {
                    if data.len() > MAX_WS_MESSAGE { return; }
                    if tcp_write.write_all(&data).await.is_err() { return; }
                }
                Message::Close(_) => return,
                Message::Ping(_) | Message::Pong(_) | Message::Text(_) => {
                    // Text frames are not part of the protocol; ignore pings/pongs (axum handles).
                    if matches!(msg, Message::Text(_)) { return; }
                }
            }
        }
    });

    let tcp_to_ws = tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = match tcp_read.read(&mut buf).await {
                Ok(0) => return,
                Ok(n) => n,
                Err(_) => return,
            };
            if ws_tx.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() { return; }
        }
    });

    tokio::select! {
        _ = ws_to_tcp => {},
        _ = tcp_to_ws => {},
    }
    Ok(())
}


