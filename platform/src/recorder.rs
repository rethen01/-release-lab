//! Мост рекордера: WebSocket /recorder/ws и SSE /recorder/sse + POST /recorder/rpc
//! поверх движка engine::Session. Кадры JPEG кодируются в base64 для интерфейса.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, OnceCell};
use tokio_stream::wrappers::BroadcastStream;

use crate::AppState;

pub enum Cmd {
    Open(String),
    Nav(String),
    Rec(bool),
    Mouse(engine::MouseInput),
    Key(engine::KeyInput),
    Insert(String),
    Stop,
    Preview {
        url: String,
        steps: Vec<engine::Step>,
        values: HashMap<String, String>,
    },
    Eval {
        id: Value,
        expr: String,
    },
    Close,
}

#[derive(Clone)]
pub struct RecorderHub {
    pub browser: Arc<OnceCell<engine::Browser>>,
    pub base_url: String,
    sse: Arc<StdMutex<HashMap<String, mpsc::UnboundedSender<Cmd>>>>,
}

impl RecorderHub {
    pub fn new(browser: Arc<OnceCell<engine::Browser>>, base_url: String) -> Self {
        Self { browser, base_url, sse: Arc::new(StdMutex::new(HashMap::new())) }
    }
}

/// Любой адрес страницы продукта переводим на внутренний (как internalUrl прототипа).
fn internal_url(base: &str, u: &str) -> String {
    if let Some(pos) = u.find("/product/") {
        let id: String = u[pos + 9..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !id.is_empty() {
            return format!("{base}/product/{id}");
        }
    }
    if u.starts_with("http://") || u.starts_with("https://") {
        u.to_string()
    } else {
        format!("{base}/{}", u.trim_start_matches('/'))
    }
}

fn parse_cmd(v: &Value) -> Option<Cmd> {
    let t = v["t"].as_str()?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    Some(match t {
        "open" => Cmd::Open(s("url")),
        "nav" => Cmd::Nav(s("url")),
        "rec" => Cmd::Rec(v["on"].as_bool().unwrap_or(false)),
        "mouse" => {
            let kind = s("kind");
            Cmd::Mouse(engine::MouseInput {
                buttons: v["buttons"].as_i64().unwrap_or(if kind == "mousePressed" { 1 } else { 0 }),
                click_count: v["clickCount"].as_i64().unwrap_or(if kind == "mouseMoved" { 0 } else { 1 }),
                kind,
                x: v["x"].as_f64().unwrap_or(0.0),
                y: v["y"].as_f64().unwrap_or(0.0),
                button: v["button"].as_str().unwrap_or("left").to_string(),
                delta_x: v["deltaX"].as_f64().unwrap_or(0.0),
                delta_y: v["deltaY"].as_f64().unwrap_or(0.0),
            })
        }
        "key" => Cmd::Key(engine::KeyInput {
            down: s("kind") == "down",
            key: s("key"),
            code: s("code"),
            text: v["text"].as_str().map(String::from),
            shift: v["shift"].as_bool().unwrap_or(false),
            ctrl: v["ctrl"].as_bool().unwrap_or(false),
            alt: v["alt"].as_bool().unwrap_or(false),
            meta: v["meta"].as_bool().unwrap_or(false),
        }),
        "insert" => Cmd::Insert(s("text")),
        "stop" => Cmd::Stop,
        "preview" => Cmd::Preview {
            url: s("url"),
            steps: serde_json::from_value(v["steps"].clone()).unwrap_or_default(),
            values: v["values"]
                .as_object()
                .map(|o| {
                    o.iter()
                        .map(|(k, val)| (k.clone(), val.as_str().unwrap_or("").to_string()))
                        .collect()
                })
                .unwrap_or_default(),
        },
        "eval" => Cmd::Eval { id: v["id"].clone(), expr: s("expr") },
        "close" => Cmd::Close,
        _ => return None,
    })
}

fn send_cmd(tx: &mpsc::UnboundedSender<Cmd>, v: &Value) {
    if v["t"] == "batch" {
        for it in v["items"].as_array().cloned().unwrap_or_default() {
            if let Some(c) = parse_cmd(&it) {
                let _ = tx.send(c);
            }
        }
    } else if let Some(c) = parse_cmd(v) {
        let _ = tx.send(c);
    }
}

fn step_json(r: &engine::StepResult) -> Value {
    let mut j = json!({ "title": r.title, "status": r.status.as_str(), "ms": r.ms });
    if let Some(e) = &r.error {
        j["error"] = json!(e);
    }
    if let Some(o) = &r.output {
        j["output"] = json!(o);
    }
    j
}

async fn recv_ev(
    rx: &mut Option<mpsc::UnboundedReceiver<engine::SessionEvent>>,
) -> Option<engine::SessionEvent> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

async fn get_browser<'a>(
    browser: &'a Arc<OnceCell<engine::Browser>>,
    events: &broadcast::Sender<Value>,
) -> Option<&'a engine::Browser> {
    match browser
        .get_or_try_init(|| async {
            engine::Browser::launch().await.map_err(|e| e.to_string())
        })
        .await
    {
        Ok(b) => Some(b),
        Err(e) => {
            let _ = events.send(json!({ "t": "error", "message": e }));
            None
        }
    }
}

/// Актор сессии: команды из WS/RPC, события движка → подписчикам.
async fn actor(
    browser: Arc<OnceCell<engine::Browser>>,
    base: String,
    lite: bool,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    events: broadcast::Sender<Value>,
) {
    let mut session: Option<engine::Session> = None;
    let mut ev_rx: Option<mpsc::UnboundedReceiver<engine::SessionEvent>> = None;

    loop {
        tokio::select! {
            cmd = cmds.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    Cmd::Close => {
                        if let Some(s) = session.take() { s.close().await; }
                        ev_rx = None;
                    }
                    Cmd::Open(url) => {
                        if let Some(s) = session.take() { s.close().await; }
                        ev_rx = None;
                        let url = internal_url(&base, &url);
                        let Some(b) = get_browser(&browser, &events).await else { continue };
                        match engine::Session::open(b, &url, engine::SessionOptions { lite }).await {
                            Ok((s, rx)) => { session = Some(s); ev_rx = Some(rx); }
                            Err(e) => { let _ = events.send(json!({ "t": "error", "message": e.to_string() })); }
                        }
                    }
                    Cmd::Nav(url) => {
                        if let Some(s) = &session {
                            let url = internal_url(&base, &url);
                            if let Err(e) = s.navigate(&url).await {
                                let _ = events.send(json!({ "t": "error", "message": e.to_string() }));
                            }
                        }
                    }
                    Cmd::Rec(on) => { if let Some(s) = &session { let _ = s.rec(on).await; } }
                    Cmd::Mouse(m) => { if let Some(s) = &session { let _ = s.mouse(m).await; } }
                    Cmd::Key(k) => { if let Some(s) = &session { let _ = s.key(k).await; } }
                    Cmd::Insert(t) => { if let Some(s) = &session { let _ = s.insert(&t).await; } }
                    Cmd::Stop => { if let Some(s) = &session { let _ = s.stop().await; } }
                    Cmd::Eval { id, expr } => {
                        if let Some(s) = &session {
                            match s.eval(&expr).await {
                                Ok(v) => { let _ = events.send(json!({ "t": "eval-result", "id": id, "value": v })); }
                                Err(e) => { let _ = events.send(json!({ "t": "error", "message": e.to_string() })); }
                            }
                        }
                    }
                    Cmd::Preview { url, steps, values } => {
                        let url = internal_url(&base, &url);
                        let Some(b) = get_browser(&browser, &events).await else { continue };
                        match engine::execute_steps(b, &url, &steps, &values).await {
                            Ok(out) => {
                                let _ = events.send(json!({
                                    "t": "preview-done", "ok": out.ok,
                                    "steps": out.steps.iter().map(step_json).collect::<Vec<_>>(),
                                    "saved": out.saved
                                }));
                            }
                            Err(e) => {
                                let _ = events.send(json!({ "t": "preview-done", "ok": false, "steps": [], "error": e.to_string() }));
                            }
                        }
                    }
                }
            }
            ev = recv_ev(&mut ev_rx) => {
                let Some(ev) = ev else { continue };
                let j = match ev {
                    engine::SessionEvent::Ready { url } => json!({ "t": "ready", "url": url }),
                    engine::SessionEvent::Frame { data, w, h } => json!({
                        "t": "frame",
                        "data": base64::engine::general_purpose::STANDARD.encode(data),
                        "w": w, "h": h
                    }),
                    engine::SessionEvent::Url { url } => json!({ "t": "url", "url": url }),
                    engine::SessionEvent::Action { action, index } => json!({ "t": "action", "action": action, "index": index }),
                    engine::SessionEvent::ActionUpdate { action, index } => json!({ "t": "action-update", "action": action, "index": index }),
                    engine::SessionEvent::Actions { actions, start_url } => json!({ "t": "actions", "actions": actions, "startUrl": start_url }),
                    engine::SessionEvent::RecState { on } => json!({ "t": "rec-state", "on": on }),
                    engine::SessionEvent::Error { message } => json!({ "t": "error", "message": message }),
                };
                let _ = events.send(j);
            }
        }
    }
    if let Some(s) = session.take() {
        s.close().await;
    }
}

pub async fn ws_handler(ws: WebSocketUpgrade, State(st): State<AppState>) -> Response {
    ws.on_upgrade(move |socket| ws_conn(socket, st))
}

async fn ws_conn(socket: WebSocket, st: AppState) {
    let (mut sink, mut stream) = socket.split();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = broadcast::channel::<Value>(256);
    tokio::spawn(actor(
        st.hub.browser.clone(),
        st.hub.base_url.clone(),
        false,
        cmd_rx,
        ev_tx.clone(),
    ));
    let hello = json!({ "t": "hello", "mode": "chromium", "transport": "ws" });
    let _ = sink.send(Message::Text(hello.to_string())).await;
    loop {
        tokio::select! {
            msg = stream.next() => match msg {
                Some(Ok(Message::Text(txt))) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                        send_cmd(&cmd_tx, &v);
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
            ev = ev_rx.recv() => match ev {
                Ok(v) => {
                    if sink.send(Message::Text(v.to_string())).await.is_err() { break; }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            },
        }
    }
    let _ = cmd_tx.send(Cmd::Close);
}

struct SseGuard {
    hub: RecorderHub,
    sid: String,
    cmd_tx: mpsc::UnboundedSender<Cmd>,
}

impl Drop for SseGuard {
    fn drop(&mut self) {
        self.hub.sse.lock().unwrap().remove(&self.sid);
        let _ = self.cmd_tx.send(Cmd::Close);
    }
}

fn clean_sid(q: &HashMap<String, String>) -> String {
    q.get("sid")
        .map(|s| {
            s.chars()
                .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
                .take(32)
                .collect()
        })
        .unwrap_or_default()
}

pub async fn sse_handler(
    Query(q): Query<HashMap<String, String>>,
    State(st): State<AppState>,
) -> Result<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>, Response> {
    let sid = clean_sid(&q);
    if sid.is_empty() {
        return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": "sid required" }))).into_response());
    }
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = broadcast::channel::<Value>(256);
    tokio::spawn(actor(
        st.hub.browser.clone(),
        st.hub.base_url.clone(),
        true,
        cmd_rx,
        ev_tx.clone(),
    ));
    st.hub.sse.lock().unwrap().insert(sid.clone(), cmd_tx.clone());
    let _ = ev_tx.send(json!({ "t": "hello", "mode": "chromium", "transport": "sse" }));

    let guard = SseGuard { hub: st.hub.clone(), sid, cmd_tx };
    let stream = futures_util::stream::unfold(
        (BroadcastStream::new(ev_rx), guard),
        |(mut rx, guard)| async move {
            loop {
                match rx.next().await {
                    Some(Ok(v)) => {
                        return Some((Ok(Event::default().json_data(v).unwrap()), (rx, guard)));
                    }
                    Some(Err(_)) => continue, // Lagged — пропускаем
                    None => return None,
                }
            }
        },
    );
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping")))
}

pub async fn rpc_handler(
    Query(q): Query<HashMap<String, String>>,
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, Response> {
    let sid = clean_sid(&q);
    let tx = st.hub.sse.lock().unwrap().get(&sid).cloned();
    let Some(tx) = tx else {
        return Err((StatusCode::NOT_FOUND, Json(json!({ "error": "нет сессии" }))).into_response());
    };
    send_cmd(&tx, &body);
    Ok(Json(json!({ "ok": true })))
}

pub async fn source_handler() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        engine::recorder_source(),
    )
}