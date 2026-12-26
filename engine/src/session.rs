//! Сессия записи: скринкаст с прореживанием и обязательной доставкой последнего кадра,
//! ввод отдельным каналом, семантические действия из DOM через биндинг __rlRecord.
//! Кадры отдаются байтами JPEG, не base64.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, Mutex};

use crate::browser::{Browser, Page};
use crate::cdp::{Cdp, CdpError, CdpEvent};
use crate::model::{ActionType, RecordedAction};

const RECORDER_JS: &str = include_str!("../js/recorder.js");
const FRAME_INTERVAL: Duration = Duration::from_millis(70); // ~14 к/с, как в прототипе

#[derive(Debug, Clone, Copy, Default)]
pub struct SessionOptions {
    pub lite: bool,
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    Ready {
        url: String,
    },
    Frame {
        data: Vec<u8>,
        w: u32,
        h: u32,
    },
    Url {
        url: String,
    },
    Action {
        action: RecordedAction,
        index: usize,
    },
    ActionUpdate {
        action: RecordedAction,
        index: usize,
    },
    Actions {
        actions: Vec<RecordedAction>,
        start_url: String,
    },
    RecState {
        on: bool,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone)]
pub struct MouseInput {
    pub kind: String, // mousePressed | mouseReleased | mouseMoved | mouseWheel
    pub x: f64,
    pub y: f64,
    pub button: String,
    pub buttons: i64,
    pub click_count: i64,
    pub delta_x: f64,
    pub delta_y: f64,
}

impl MouseInput {
    pub fn click(x: f64, y: f64) -> (Self, Self) {
        let base = Self {
            kind: "mousePressed".into(),
            x,
            y,
            button: "left".into(),
            buttons: 1,
            click_count: 1,
            delta_x: 0.0,
            delta_y: 0.0,
        };
        let up = Self {
            kind: "mouseReleased".into(),
            buttons: 0,
            ..base.clone()
        };
        (base, up)
    }
}

#[derive(Debug, Clone)]
pub struct KeyInput {
    pub down: bool,
    pub key: String,
    pub code: String,
    pub text: Option<String>,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

impl KeyInput {
    pub fn tap(key: &str, code: &str) -> (Self, Self) {
        let down = Self {
            down: true,
            key: key.into(),
            code: code.into(),
            text: None,
            shift: false,
            ctrl: false,
            alt: false,
            meta: false,
        };
        let up = Self {
            down: false,
            ..down.clone()
        };
        (down, up)
    }

    pub fn char(ch: char) -> (Self, Self) {
        let s = ch.to_string();
        let down = Self {
            down: true,
            key: s.clone(),
            code: format!("Key{}", ch.to_ascii_uppercase()),
            text: Some(s),
            shift: false,
            ctrl: false,
            alt: false,
            meta: false,
        };
        let up = Self {
            down: false,
            text: None,
            ..down.clone()
        };
        (down, up)
    }
}

fn vk_named(key: &str) -> Option<i64> {
    Some(match key {
        "Enter" => 13,
        "Tab" => 9,
        "Backspace" => 8,
        "Escape" => 27,
        "Delete" => 46,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "Home" => 36,
        "End" => 35,
        "PageUp" => 33,
        "PageDown" => 34,
        _ => return None,
    })
}

fn vk_punct(ch: char) -> Option<i64> {
    Some(match ch {
        ' ' => 32,
        '.' => 190,
        ',' => 188,
        '-' => 189,
        '/' => 191,
        ';' => 186,
        '=' => 187,
        '[' => 219,
        ']' => 221,
        '\\' => 220,
        '\'' => 222,
        '`' => 192,
        _ => return None,
    })
}

/// Буквы требуют код ЗАГЛАВНОЙ (иначе Ctrl+A вставил бы «a») — порт vkFor прототипа.
pub fn vk_for(s: &str) -> i64 {
    let ch = match s.chars().next() {
        Some(c) => c,
        None => return 0,
    };
    if let Some(v) = vk_named(s) {
        return v;
    }
    if let Some(v) = vk_punct(ch) {
        return v;
    }
    if ch.is_ascii_alphabetic() {
        return ch.to_ascii_uppercase() as i64;
    }
    ch as i64
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[derive(Default)]
struct Shared {
    recording: bool,
    actions: Vec<RecordedAction>,
    start_url: String,
}

pub struct Session {
    page: Page,
    shared: Arc<Mutex<Shared>>,
    tx: mpsc::UnboundedSender<SessionEvent>,
    pump: tokio::task::JoinHandle<()>,
}

impl Session {
    pub async fn open(
        browser: &Browser,
        url: &str,
        opts: SessionOptions,
    ) -> Result<(Self, mpsc::UnboundedReceiver<SessionEvent>), CdpError> {
        let page = browser.new_page().await?;
        let setup = async {
            page.call("Runtime.addBinding", json!({ "name": "__rlRecord" })).await?;
            page.call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": RECORDER_JS })).await?;
            Ok::<(), CdpError>(())
        }.await;
        if let Err(e) = setup { page.close().await; return Err(e); }

        let shared = Arc::new(Mutex::new(Shared::default()));
        let (tx, rx) = mpsc::unbounded_channel();
        let cdp_events = page.cdp.subscribe();
        let pump = tokio::spawn(pump_task(
            page.cdp.clone(),
            page.session_id.clone(),
            shared.clone(),
            tx.clone(),
            cdp_events,
        ));

        if let Err(e) = async { page.navigate(url).await?; page.wait_ready(Duration::from_secs(20)).await }.await {
            pump.abort(); page.close().await; return Err(e);
        }

        let screencast = if opts.lite {
            json!({ "format": "jpeg", "quality": 55, "maxWidth": 1100, "maxHeight": 700, "everyNthFrame": 1 })
        } else {
            json!({ "format": "jpeg", "quality": 80, "maxWidth": 1920, "maxHeight": 1080, "everyNthFrame": 1 })
        };
        if let Err(e) = page.call("Page.startScreencast", screencast).await { pump.abort(); page.close().await; return Err(e); }

        let url_now = page
            .evaluate("location.href")
            .await
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_else(|| url.to_string());
        let _ = tx.send(SessionEvent::Ready { url: url_now });

        Ok((
            Self {
                page,
                shared,
                tx,
                pump,
            },
            rx,
        ))
    }

    pub async fn current_url(&self) -> Result<String, CdpError> {
        Ok(self
            .page
            .evaluate("location.href")
            .await?
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    pub async fn rec(&self, on: bool) -> Result<(), CdpError> {
        {
            let mut st = self.shared.lock().await;
            if on {
                st.actions.clear();
                st.start_url = self.current_url().await?;
            }
            st.recording = on;
        }
        self.page
            .evaluate(&format!(
                "window.__rlSetEnabled && window.__rlSetEnabled({on})"
            ))
            .await?;
        let _ = self.tx.send(SessionEvent::RecState { on });
        Ok(())
    }

    pub async fn navigate(&self, url: &str) -> Result<(), CdpError> {
        self.page.navigate(url).await?;
        self.page.wait_ready(Duration::from_secs(20)).await
    }

    pub async fn mouse(&self, m: MouseInput) -> Result<(), CdpError> {
        self.page
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": m.kind, "x": m.x, "y": m.y,
                    "button": m.button, "buttons": m.buttons, "clickCount": m.click_count,
                    "deltaX": m.delta_x, "deltaY": m.delta_y
                }),
            )
            .await?;
        Ok(())
    }

    pub async fn click_at(&self, x: f64, y: f64) -> Result<(), CdpError> {
        let (down, up) = MouseInput::click(x, y);
        self.mouse(down).await?;
        self.mouse(up).await
    }

    pub async fn key(&self, m: KeyInput) -> Result<(), CdpError> {
        let vk = match &m.text {
            Some(t) if t.chars().count() == 1 => vk_for(t),
            _ => vk_for(&m.key),
        };
        let modifiers =
            ((m.shift as i64) * 8) | ((m.ctrl as i64) * 2) | (m.alt as i64) | (m.meta as i64);
        let mut p = json!({
            "key": m.key, "code": m.code,
            "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk,
            "modifiers": modifiers
        });
        if m.down {
            p["type"] = json!(if m.text.is_some() {
                "keyDown"
            } else {
                "rawKeyDown"
            });
            if let Some(t) = &m.text {
                p["text"] = json!(t);
                p["unmodifiedText"] = json!(t);
            }
        } else {
            p["type"] = json!("keyUp");
        }
        self.page.call("Input.dispatchKeyEvent", p).await?;
        Ok(())
    }

    pub async fn tap_key(&self, key: &str, code: &str) -> Result<(), CdpError> {
        let (down, up) = KeyInput::tap(key, code);
        self.key(down).await?;
        self.key(up).await
    }

    pub async fn insert(&self, text: &str) -> Result<(), CdpError> {
        self.page
            .call("Input.insertText", json!({ "text": text }))
            .await?;
        Ok(())
    }

    pub async fn eval(&self, expr: &str) -> Result<Value, CdpError> {
        self.page.evaluate(expr).await
    }

    pub async fn stop(&self) -> Result<(Vec<RecordedAction>, String), CdpError> {
        let (actions, start_url) = {
            let mut st = self.shared.lock().await;
            st.recording = false;
            (st.actions.clone(), st.start_url.clone())
        };
        let _ = self
            .page
            .evaluate("window.__rlSetEnabled && window.__rlSetEnabled(false)")
            .await;
        let _ = self.tx.send(SessionEvent::Actions {
            actions: actions.clone(),
            start_url: start_url.clone(),
        });
        Ok((actions, start_url))
    }

    pub async fn close(&self) {
        self.pump.abort();
        self.page.close().await;
    }
}

async fn pump_task(
    cdp: Arc<Cdp>,
    sid: String,
    shared: Arc<Mutex<Shared>>,
    tx: mpsc::UnboundedSender<SessionEvent>,
    mut rx: broadcast::Receiver<CdpEvent>,
) {
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    let mut pending: Option<(Vec<u8>, u32, u32)> = None;
    let mut timer = Box::pin(tokio::time::sleep(Duration::from_secs(3600)));
    let mut timer_armed = false;

    loop {
        tokio::select! {
            ev = rx.recv() => {
                let ev = match ev {
                    Ok(e) => e,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                if ev.session_id.as_deref() != Some(sid.as_str()) { continue; }
                match ev.method.as_str() {
                    "Runtime.bindingCalled" => {
                        if ev.params.get("name").and_then(|n| n.as_str()) != Some("__rlRecord") { continue; }
                        let payload = ev.params.get("payload").and_then(|p| p.as_str()).unwrap_or("");
                        let mut a: RecordedAction = match serde_json::from_str(payload) {
                            Ok(a) => a,
                            Err(_) => continue,
                        };
                        if a.secret { a.value = None; }
                        a.ts = now_ms();
                        let mut st = shared.lock().await;
                        a.id = format!("a{}", st.actions.len() + 1);
                        let coalesce = a.kind == ActionType::Fill
                            && st.actions.last().map(|l| l.kind == ActionType::Fill && l.locator == a.locator).unwrap_or(false);
                        if coalesce {
                            let idx = st.actions.len() - 1;
                            st.actions[idx].value = a.value.clone();
                            let upd = st.actions[idx].clone();
                            let _ = tx.send(SessionEvent::ActionUpdate { action: upd, index: idx });
                        } else {
                            st.actions.push(a.clone());
                            let _ = tx.send(SessionEvent::Action { action: a, index: st.actions.len() - 1 });
                        }
                    }
                    "Page.screencastFrame" => {
                        let frame_sid = ev.params.get("sessionId").and_then(|s| s.as_u64()).unwrap_or(0);
                        let cdp2 = cdp.clone();
                        let sid2 = sid.clone();
                        tokio::spawn(async move {
                            let _ = cdp2.call_session(&sid2, "Page.screencastFrameAck", json!({ "sessionId": frame_sid })).await;
                        });
                        let data = ev.params.get("data").and_then(|d| d.as_str()).unwrap_or("");
                        let bytes = match base64::engine::general_purpose::STANDARD.decode(data) {
                            Ok(b) => b,
                            Err(_) => continue,
                        };
                        let meta = &ev.params["metadata"];
                        let w = meta["deviceWidth"].as_u64().unwrap_or(0) as u32;
                        let h = meta["deviceHeight"].as_u64().unwrap_or(0) as u32;
                        let now = Instant::now();
                        let elapsed = now.duration_since(last_emit);
                        if elapsed >= FRAME_INTERVAL {
                            last_emit = now;
                            pending = None;
                            timer_armed = false;
                            let _ = tx.send(SessionEvent::Frame { data: bytes, w, h });
                        } else {
                            pending = Some((bytes, w, h));
                            if !timer_armed {
                                timer_armed = true;
                                timer.as_mut().reset(tokio::time::Instant::now() + (FRAME_INTERVAL - elapsed));
                            }
                        }
                    }
                    "Page.frameNavigated" => {
                        let frame = &ev.params["frame"];
                        if frame.get("parentId").is_some() { continue; }
                        let url = frame["url"].as_str().unwrap_or("").to_string();
                        let _ = tx.send(SessionEvent::Url { url });
                        let recording = shared.lock().await.recording;
                        if recording {
                            let cdp2 = cdp.clone();
                            let sid2 = sid.clone();
                            tokio::spawn(async move {
                                let _ = cdp2.call_session(&sid2, "Runtime.evaluate",
                                    json!({ "expression": "window.__rlSetEnabled && window.__rlSetEnabled(true)" })).await;
                            });
                        }
                    }
                    _ => {}
                }
            }
            _ = &mut timer, if timer_armed => {
                timer_armed = false;
                if let Some((data, w, h)) = pending.take() {
                    last_emit = Instant::now();
                    let _ = tx.send(SessionEvent::Frame { data, w, h });
                }
            }
        }
        if tx.is_closed() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_letters_uppercase() {
        assert_eq!(vk_for("a"), 65);
        assert_eq!(vk_for("A"), 65);
    }

    #[test]
    fn vk_named_and_punct() {
        assert_eq!(vk_for("Enter"), 13);
        assert_eq!(vk_for("Tab"), 9);
        assert_eq!(vk_for(" "), 32);
        assert_eq!(vk_for("."), 190);
    }
}
