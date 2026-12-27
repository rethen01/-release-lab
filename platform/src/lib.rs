//! Release Lab — платформа приёмки релизов.
//! REST + живые обновления (WS/SSE) + рекордер поверх Rust-движка.

pub mod api;
pub mod auth;
pub mod driver;
pub mod osinstall;
pub mod pvelab;
pub mod recorder;
pub mod runengine;
pub mod seed;
pub mod store;
pub mod util;

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, State};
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
use crate::{auth::Session, store::BusEvent};

/// Три интерфейса вшиты в бинарник; старые варианты сохранены для отката.
pub static WEB: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/web");
pub static WEB_WORKSPACE: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/web-workspace");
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
        .route("/api/pve-lab/config", get(pvelab::settings).post(pvelab::save_settings).layer(axum::extract::DefaultBodyLimit::max(128 * 1024)))
        .route("/api/pve-lab/inventory", get(pvelab::inventory))
        .route("/api/pve-lab/experiment", post(pvelab::experiment).layer(axum::extract::DefaultBodyLimit::max(5 * 1024 * 1024)))
        .route("/api/auth/login", post(api::login))
        .route("/api/auth/logout", post(api::logout))
        .route("/api/auth/me", get(api::me))
        .route("/api/auth/password", post(api::password))
        .route("/api/ui", post(api::ui_switch))
        .route("/api/workspaces", get(api::workspaces_list).post(api::workspaces_create))
        .route("/api/workspaces/:id", patch(api::workspaces_patch))
        .route("/api/stands", get(api::stands_list).post(api::stands_create))
        .route("/api/stands/:id", get(api::stands_get).delete(api::stands_delete))
        .route("/api/stands/:id/vms", post(api::vm_create))
        .route("/api/stands/:id/vms/:vmId/power", post(api::vm_power))
        .route("/api/scenarios", get(api::scenarios_list).post(api::scenarios_create))
        .route("/api/scenarios/:id", get(api::scenarios_get).patch(api::scenarios_patch).delete(api::scenarios_delete))
        .route("/api/pipelines", get(api::pipelines_list).post(api::pipelines_create))
        .route("/api/pipelines/:id", patch(api::pipelines_patch).delete(api::pipelines_delete))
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
    // A+B по умолчанию; cookie rl_ui сохраняет выбор старого интерфейса.
    let mode = headers.get(header::COOKIE).and_then(|v| v.to_str().ok())
        .and_then(|c| c.split(';').find_map(|part| part.trim().strip_prefix("rl_ui=")));
    let dir = match mode { Some("classic") => &WEB_CLASSIC, Some("new") => &WEB, _ => &WEB_WORKSPACE };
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

async fn event_payload(st: &AppState, session: &Session, event: BusEvent) -> Option<serde_json::Value> {
    // Проверяем живую сессию и актуальное членство, а не права на момент подключения.
    let sess = auth::session_user(&st.store, &session.sid).await?;
    let visible = api::visible_ws(st, &sess).await;
    match &event {
        BusEvent::Log(row) if api::log_visible(st, row, &visible).await => Some(event.to_json()),
        BusEvent::Change { collection, doc: Some(doc), .. } => {
            if collection == "workspaces" {
                // Обновление членства должно сбросить данные и у удалённого участника.
                // При этом чужие идентификаторы/документы не передаются.
                return Some(json!({ "t": "change", "collection": "workspaces", "kind": "refresh" }));
            }
            if !matches!(collection.as_str(), "stands" | "scenarios" | "runs" | "integrations" | "pipelines") { return None; }
            if !doc["workspaceId"].as_str().is_some_and(|id| visible.iter().any(|v| v == id)) { return None; }
            let mut payload = event.to_json();
            if collection == "runs" { payload["doc"] = api::public_run(st, doc.clone()).await; }
            Some(payload)
        }
        _ => None,
    }
}

async fn events_ws(ws: WebSocketUpgrade, State(st): State<AppState>, Extension(sess): Extension<Session>) -> Response {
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
                        if let Some(payload) = event_payload(&st, &sess, e).await {
                            if sink.send(Message::Text(payload.to_string())).await.is_err() { break; }
                        }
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
    Extension(sess): Extension<Session>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let hello = futures_util::stream::once(async {
        Ok(Event::default().json_data(json!({ "t": "hello", "transport": "sse" })).unwrap())
    });
    let receiver = st.store.bus.subscribe();
    let bus = BroadcastStream::new(receiver).filter_map(move |r| {
        let st = st.clone();
        let sess = sess.clone();
        async move {
            match r {
                Ok(e) => event_payload(&st, &sess, e).await.map(|p| Ok(Event::default().json_data(p).unwrap())),
                Err(_) => None,
            }
        }
    });
    Sse::new(hello.chain(bus)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping"))
}
