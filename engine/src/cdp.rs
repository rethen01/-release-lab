//! CDP-клиент: один WebSocket, корреляция запросов по id, поток событий, таймауты.
//! Поддерживает flatten-сессии (sessionId) — страницы живут в одном соединении с браузером.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Clone)]
pub struct CdpEvent {
    pub method: String,
    pub params: Value,
    pub session_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum CdpError {
    #[error("cdp: {0}")]
    Protocol(String),
    #[error("cdp: таймаут ожидания {0}")]
    Timeout(String),
    #[error("cdp: соединение закрыто")]
    Closed,
    #[error("cdp: транспорт: {0}")]
    Transport(String),
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, CdpError>>>>>;

struct PendingGuard { pending: Pending, id: u64 }
impl Drop for PendingGuard {
    fn drop(&mut self) { self.pending.lock().unwrap().remove(&self.id); }
}

pub struct Cdp {
    out: mpsc::UnboundedSender<Message>,
    pending: Pending,
    events: broadcast::Sender<CdpEvent>,
    next_id: AtomicU64,
    closed: Arc<AtomicBool>,
}

impl Cdp {
    pub async fn connect(ws_url: &str) -> Result<Self, CdpError> {
        let (ws, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|e| CdpError::Transport(e.to_string()))?;
        let (mut sink, mut stream) = ws.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let (ev_tx, _) = broadcast::channel(1024);
        let closed = Arc::new(AtomicBool::new(false));
        let reader_closed = closed.clone();

        tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                if sink.send(msg).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });

        let p2 = pending.clone();
        let e2 = ev_tx.clone();
        tokio::spawn(async move {
            while let Some(msg) = stream.next().await {
                match msg {
                    Ok(Message::Text(txt)) => {
                        let v: Value = match serde_json::from_str(&txt) {
                            Ok(v) => v,
                            Err(_) => continue,
                        };
                        if let Some(id) = v.get("id").and_then(|x| x.as_u64()) {
                            let mut map = p2.lock().unwrap();
                            if let Some(tx) = map.remove(&id) {
                                let res = if let Some(err) = v.get("error") {
                                    Err(CdpError::Protocol(
                                        err.get("message")
                                            .and_then(|m| m.as_str())
                                            .unwrap_or("неизвестная ошибка")
                                            .to_string(),
                                    ))
                                } else {
                                    Ok(v.get("result").cloned().unwrap_or(Value::Null))
                                };
                                let _ = tx.send(res);
                            }
                        } else if let Some(method) = v.get("method").and_then(|m| m.as_str()) {
                            let _ = e2.send(CdpEvent {
                                method: method.to_string(),
                                params: v.get("params").cloned().unwrap_or(Value::Null),
                                session_id: v
                                    .get("sessionId")
                                    .and_then(|s| s.as_str())
                                    .map(String::from),
                            });
                        }
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => {}
                }
            }
            reader_closed.store(true, Ordering::SeqCst);
            let mut map = p2.lock().unwrap();
            for (_, tx) in map.drain() {
                let _ = tx.send(Err(CdpError::Closed));
            }
            drop(e2);
        });

        Ok(Self {
            out: out_tx,
            pending,
            events: ev_tx,
            next_id: AtomicU64::new(1),
            closed,
        })
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.call_inner(None, method, params, Duration::from_secs(30))
            .await
    }

    pub async fn call_session(
        &self,
        session_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        self.call_inner(Some(session_id), method, params, Duration::from_secs(30))
            .await
    }

    pub async fn call_timeout(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        self.call_inner(session_id, method, params, timeout).await
    }

    async fn call_inner(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session_id {
            msg["sessionId"] = json!(s);
        }
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().unwrap();
            if self.closed.load(Ordering::SeqCst) { return Err(CdpError::Closed); }
            pending.insert(id, tx);
        }
        // В том числе при timeout/drop внешнего future (например, отмена шага).
        let _guard = PendingGuard { pending: self.pending.clone(), id };
        self.out
            .send(Message::Text(msg.to_string()))
            .map_err(|_| CdpError::Closed)?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(CdpError::Closed),
            Err(_) => {
                Err(CdpError::Timeout(method.to_string()))
            }
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CdpEvent> {
        self.events.subscribe()
    }

    pub fn close(&self) {
        let _ = self.out.send(Message::Close(None));
    }
}
