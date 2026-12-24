//! Release Lab — платформа приёмки релизов.
//! REST + живые обновления (WS/SSE) + рекордер поверх Rust-движка.

pub mod api;
pub mod auth;
pub mod driver;
pub mod recorder;
pub mod runengine;
pub mod seed;
pub mod store;
pub mod util;

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::middleware;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use include_dir::{include_dir, Dir};
use serde_json::json;
use tokio::sync::OnceCell;
use tokio_stream::wrappers::BroadcastStream;
use tower_http::cors::CorsLayer;

/// Новый упрощённый UI вшивается в бинарник; классический сохранён для отката.
pub static WEB: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/web");
pub static WEB_CLASSIC: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/web-classic");

#[derive(Clone)]
pub struct AppState {
    pub store: store::Store,
    pub run: runengine::RunEngine,
    pub hub: recorder::RecorderHub,
    pub browser: Arc<OnceCell<engine::Browser>>,
}

pub fn build_router(st: AppState) -> Router {
    Router::new()
        .route("/healthz", get(api::healthz))
        .route("/api/bootstrap", get(api::bootstrap))
        .route("/api/auth/login", post(api::login))
        .route("/api/auth/logout", post(api::logout))
        .route("/api/auth/me", get(api::me))
        .route("/api/auth/password", post(api::password))
        .route("/api/ui", post(api::ui_switch))
        .route("/api/workspaces", get(api::workspaces_list).post(api::workspaces_create))
        .route("/api/workspaces/:id", patch(api::workspaces_patch))
        .route("/api/stands", get(api::stands_list).post(api::stands_create))
        .route("/api/stands/:id", get(api::stands_get).delete(api::stands_delete))
        .route("/api/stands/:id/vms/:vmId/power", post(api::vm_power))
        .route("/api/scenarios", get(api::scenarios_list).post(api::scenarios_create))
        .route("/api/scenarios/:id", get(api::scenarios_get).patch(api::scenarios_patch).delete(api::scenarios_delete))
        .route("/api/runs", get(api::runs_list).post(api::runs_create))
        .route("/api/runs/:id", get(api::runs_get))
        .route("/api/runs/:id/cancel", post(api::runs_cancel))
        .route("/api/logs", get(api::logs_list))
        .route("/api/integrations", get(api::integrations_list))
        .route("/api/integrations/:id", patch(api::integrations_patch))
        .route("/api/integrations/:id/test", post(api::integrations_test))
        .route("/api/vm/:vmId/config", get(api::vm_config_get).post(api::vm_config_post))
        .route("/product/:vmId", get(api::product_page))
        .route("/ws", get(events_ws))
        .route("/events", get(events_sse))
        .route("/recorder/ws", get(recorder::ws_handler))
        .route("/recorder/sse", get(recorder::sse_handler))
        .route("/recorder/rpc", post(recorder::rpc_handler))
        .route("/recorder/source", get(recorder::source_handler))
        .fallback(get(static_handler))
        .layer(middleware::from_fn_with_state(st.clone(), api::auth_mw))
        .layer(CorsLayer::permissive())
        .with_state(st)
}

fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

async fn static_handler(uri: axum::http::Uri, headers: axum::http::HeaderMap) -> Response {
    let p = uri.path().trim_start_matches('/');
    let p = if p.is_empty() { "index.html" } else { p };
    if p.contains("..") {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    // По умолчанию классический UI (новый отвергнут пользователем, ждём его бриф).
    // Новый включается cookie rl_ui=new — кнопка «← Новый интерфейс» в классическом.
    let new_ui = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(|c| c.split(';').any(|part| part.trim() == "rl_ui=new"))
        .unwrap_or(false);
    let dir = if new_ui { &WEB } else { &WEB_CLASSIC };
    match dir.get_file(p) {
        Some(f) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime(p)),
                (header::CACHE_CONTROL, "no-store"),
            ],
            f.contents().to_vec(),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

// ── живые обновления платформы ───────────────────────────────────────────────

async fn events_ws(ws: WebSocketUpgrade, State(st): State<AppState>) -> Response {
    ws.on_upgrade(move |socket: WebSocket| async move {
        let (mut sink, mut stream) = socket.split();
        let mut bus = st.store.bus.subscribe();
        let hello = json!({ "t": "hello", "transport": "ws" });
        let _ = sink.send(Message::Text(hello.to_string())).await;
        loop {
            tokio::select! {
                msg = stream.next() => match msg {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                },
                ev = bus.recv() => match ev {
                    Ok(e) => {
                        if sink.send(Message::Text(e.to_json().to_string())).await.is_err() { break; }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        }
    })
}

async fn events_sse(
    State(st): State<AppState>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let hello = futures_util::stream::once(async {
        Ok(Event::default().json_data(json!({ "t": "hello", "transport": "sse" })).unwrap())
    });
    let bus = BroadcastStream::new(st.store.bus.subscribe()).filter_map(|r| async move {
        match r {
            Ok(e) => Some(Ok(Event::default().json_data(e.to_json()).unwrap())),
            Err(_) => None,
        }
    });
    Sse::new(hello.chain(bus)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping"))
}