//! Сквозные проверки движка: запись → семантические шаги → параметр → воспроизведение.
//! Каждый тест поднимает свой Chromium и локальный сервер с фикстурой продукта;
//! глобальный лок сериализует тесты, чтобы не запускать несколько браузеров разом.

// Лок намеренно держится через await: он сериализует тесты с Chromium.
#![allow(clippy::await_holding_lock)]

use std::collections::HashMap;
use std::time::Duration;

use engine::{
    collect, execute_steps, ActionType, Browser, Locator, RecordedAction, Session, SessionEvent,
    SessionOptions, Step, StepStatus,
};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

const FIXTURE: &str = include_str!("../../fixtures/product.html");
const WAIT: Duration = Duration::from_secs(10);

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

async fn serve() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = match listener.accept().await {
                Ok(x) => x,
                Err(_) => continue,
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = FIXTURE.as_bytes();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

async fn open(
    b: &Browser,
    base: &str,
    path: &str,
) -> (Session, mpsc::UnboundedReceiver<SessionEvent>) {
    let url = format!("{base}{path}");
    Session::open(b, &url, SessionOptions::default())
        .await
        .expect("сессия должна открыться")
}

async fn wait_for(
    rx: &mut mpsc::UnboundedReceiver<SessionEvent>,
    timeout: Duration,
    mut pred: impl FnMut(&SessionEvent) -> bool,
) -> SessionEvent {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!left.is_zero(), "таймаут ожидания события");
        match tokio::time::timeout(left, rx.recv()).await {
            Ok(Some(ev)) => {
                if pred(&ev) {
                    return ev;
                }
            }
            Ok(None) => panic!("канал событий закрыт"),
            Err(_) => panic!("таймаут ожидания события"),
        }
    }
}

async fn wait_action(rx: &mut mpsc::UnboundedReceiver<SessionEvent>) -> RecordedAction {
    match wait_for(rx, WAIT, |ev| matches!(ev, SessionEvent::Action { .. })).await {
        SessionEvent::Action { action, .. } => action,
        _ => unreachable!(),
    }
}

async fn focus(s: &Session, testid: &str) {
    s.eval(&format!(
        "document.querySelector('[data-testid=\"{testid}\"]').focus()"
    ))
    .await
    .unwrap();
}

async fn center(s: &Session, testid: &str) -> (f64, f64) {
    let v = s
        .eval(&format!(
            "(() => {{ const r = document.querySelector('[data-testid=\"{testid}\"]').getBoundingClientRect(); return {{ x: r.left + r.width / 2, y: r.top + r.height / 2 }}; }})()"
        ))
        .await
        .unwrap();
    (v["x"].as_f64().unwrap(), v["y"].as_f64().unwrap())
}

fn fill_step(testid: &str, title: &str, param: Option<&str>, value: Option<&str>) -> Step {
    Step {
        kind: ActionType::Fill,
        locator: Locator::testid(testid),
        title: title.into(),
        key: None,
        param: param.map(String::from),
        value: value.map(String::from),
    }
}

fn click_step(testid: &str, title: &str) -> Step {
    Step {
        kind: ActionType::Click,
        locator: Locator::testid(testid),
        title: title.into(),
        key: None,
        param: None,
        value: None,
    }
}

fn values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

// 1. Открытие: ready и первый кадр JPEG без каких-либо действий.
#[tokio::test]
async fn open_ready_and_first_frame() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let (s, mut rx) = open(&b, &base, "/vm1/product.html").await;
    wait_for(&mut rx, WAIT, |ev| matches!(ev, SessionEvent::Ready { .. })).await;
    let frame = wait_for(&mut rx, WAIT, |ev| matches!(ev, SessionEvent::Frame { .. })).await;
    match frame {
        SessionEvent::Frame { data, w, h } => {
            assert!(data.len() > 100, "кадр должен быть настоящим JPEG");
            assert_eq!(&data[..2], &[0xFF, 0xD8], "JPEG SOI marker");
            assert!(w > 0 && h > 0);
        }
        _ => unreachable!(),
    }
    s.close().await;
    b.close().await;
}

// 2. Запись fill: настоящий ввод даёт семантическое действие с testid-локатором.
#[tokio::test]
async fn record_fill_semantic() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let (s, mut rx) = open(&b, &base, "/vm1/product.html").await;
    wait_for(&mut rx, WAIT, |ev| matches!(ev, SessionEvent::Ready { .. })).await;
    s.rec(true).await.unwrap();
    focus(&s, "hostname").await;
    s.insert("collector-01").await.unwrap();
    s.tap_key("Tab", "Tab").await.unwrap();
    let a = wait_action(&mut rx).await;
    assert_eq!(a.kind, ActionType::Fill);
    assert_eq!(a.locator, Locator::testid("hostname"));
    assert_eq!(a.value.as_deref(), Some("collector-01"));
    let (actions, start_url) = s.stop().await.unwrap();
    assert_eq!(actions.len(), 1);
    assert!(start_url.contains("/vm1/product.html"));
    s.close().await;
    b.close().await;
}

// 3. Пароль: секрет, значение не пишется, collect выносит в параметр без примера.
#[tokio::test]
async fn record_password_secret() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let (s, mut rx) = open(&b, &base, "/vm1/product.html").await;
    wait_for(&mut rx, WAIT, |ev| matches!(ev, SessionEvent::Ready { .. })).await;
    s.rec(true).await.unwrap();
    focus(&s, "admin-password").await;
    s.insert("s3cret").await.unwrap();
    s.tap_key("Tab", "Tab").await.unwrap();
    let a = wait_action(&mut rx).await;
    assert!(a.secret);
    assert_eq!(a.value.as_deref(), Some(""));
    let (actions, _) = s.stop().await.unwrap();
    let (steps, params) = collect(&actions);
    assert_eq!(steps[0].param.as_deref(), Some("admin_password"));
    assert!(steps[0].value.is_none(), "пароль не должен попасть в шаги");
    assert_eq!(params[0].example, "");
    assert!(params[0].secret);
    s.close().await;
    b.close().await;
}

// 4. Select, check и click фиксируются семантически.
#[tokio::test]
async fn record_select_check_click() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let (s, mut rx) = open(&b, &base, "/vm1/product.html").await;
    wait_for(&mut rx, WAIT, |ev| matches!(ev, SessionEvent::Ready { .. })).await;
    s.rec(true).await.unwrap();

    s.eval("(() => { const el = document.querySelector('[data-testid=region]'); el.value = 'spb'; el.dispatchEvent(new Event('change', { bubbles: true })); return true; })()")
        .await
        .unwrap();
    let a = wait_action(&mut rx).await;
    assert_eq!(a.kind, ActionType::Select);
    assert_eq!(a.locator, Locator::testid("region"));
    assert_eq!(a.value.as_deref(), Some("spb"));

    let (x, y) = center(&s, "use-tls").await;
    s.click_at(x, y).await.unwrap();
    let a = wait_action(&mut rx).await;
    assert_eq!(a.kind, ActionType::Check);
    assert_eq!(a.locator, Locator::testid("use-tls"));

    let (x, y) = center(&s, "save").await;
    s.click_at(x, y).await.unwrap();
    let a = wait_action(&mut rx).await;
    assert_eq!(a.kind, ActionType::Click);
    assert_eq!(a.locator, Locator::testid("save"));

    let (actions, _) = s.stop().await.unwrap();
    assert_eq!(actions.len(), 3);
    s.close().await;
    b.close().await;
}

// 5. Склейка fill: повторный ввод в то же поле обновляет последнее действие.
#[tokio::test]
async fn fill_coalescing() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let (s, mut rx) = open(&b, &base, "/vm1/product.html").await;
    wait_for(&mut rx, WAIT, |ev| matches!(ev, SessionEvent::Ready { .. })).await;
    s.rec(true).await.unwrap();

    focus(&s, "hostname").await;
    s.insert("a").await.unwrap();
    s.tap_key("Tab", "Tab").await.unwrap();
    let a = wait_action(&mut rx).await;
    assert_eq!(a.value.as_deref(), Some("a"));

    s.eval("(() => { const el = document.querySelector('[data-testid=hostname]'); el.focus(); el.setSelectionRange(0, el.value.length); return true; })()")
        .await
        .unwrap();
    s.insert("ab").await.unwrap();
    s.tap_key("Tab", "Tab").await.unwrap();
    let upd = wait_for(&mut rx, WAIT, |ev| {
        matches!(ev, SessionEvent::ActionUpdate { .. })
    })
    .await;
    match upd {
        SessionEvent::ActionUpdate { action, index } => {
            assert_eq!(index, 0);
            assert_eq!(action.value.as_deref(), Some("ab"));
        }
        _ => unreachable!(),
    }
    let (actions, _) = s.stop().await.unwrap();
    assert_eq!(actions.len(), 1, "повторный fill должен склеиться");
    assert_eq!(actions[0].value.as_deref(), Some("ab"));
    s.close().await;
    b.close().await;
}

// 6. Enter записывается как press.
#[tokio::test]
async fn record_press_enter() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let (s, mut rx) = open(&b, &base, "/vm1/product.html").await;
    wait_for(&mut rx, WAIT, |ev| matches!(ev, SessionEvent::Ready { .. })).await;
    s.rec(true).await.unwrap();
    focus(&s, "hostname").await;
    s.tap_key("Enter", "Enter").await.unwrap();
    let a = wait_action(&mut rx).await;
    assert_eq!(a.kind, ActionType::Press);
    assert_eq!(a.key.as_deref(), Some("Enter"));
    s.close().await;
    b.close().await;
}

// 7. Запись → параметр → воспроизведение на ДРУГОЙ странице с другим значением.
#[tokio::test]
async fn replay_param_on_other_vm() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let (s, mut rx) = open(&b, &base, "/vm1/product.html").await;
    wait_for(&mut rx, WAIT, |ev| matches!(ev, SessionEvent::Ready { .. })).await;
    s.rec(true).await.unwrap();
    focus(&s, "hostname").await;
    s.insert("collector-01").await.unwrap();
    s.tap_key("Tab", "Tab").await.unwrap();
    wait_action(&mut rx).await;
    let (x, y) = center(&s, "save").await;
    s.click_at(x, y).await.unwrap();
    wait_action(&mut rx).await;
    let (mut actions, _) = s.stop().await.unwrap();
    s.close().await;
    assert_eq!(actions.len(), 2);

    actions[0].param = Some("hostname".into());
    let (steps, params) = collect(&actions);
    assert_eq!(params[0].example, "collector-01");

    let url = format!("{base}/vm2/product.html");
    let out = execute_steps(&b, &url, &steps, &values(&[("hostname", "collector-02")]))
        .await
        .unwrap();
    assert!(out.ok, "шаги должны выполниться: {:?}", out.steps);
    let saved: Value = out.saved.expect("конфигурация должна сохраниться");
    assert_eq!(saved["hostname"], "collector-02");
    // Сохранённый сценарий не изменился: параметр на месте, значения нет.
    assert_eq!(steps[0].param.as_deref(), Some("hostname"));
    assert!(steps[0].value.is_none());
    assert_eq!(actions[0].value.as_deref(), Some("collector-01"));
    b.close().await;
}

// 8. Канонический сценарий из seed прототипа: все параметры подставлены.
#[tokio::test]
async fn replay_canonical_scenario() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let steps = vec![
        fill_step(
            "hostname",
            "Заполнить «Имя узла (Hostname)»",
            Some("hostname"),
            None,
        ),
        fill_step(
            "domain-controller",
            "Заполнить «IP контроллера домена»",
            Some("domain_controller"),
            None,
        ),
        fill_step(
            "domain-name",
            "Заполнить «Домен»",
            None,
            Some("lab.example.local"),
        ),
        fill_step(
            "management-server",
            "Заполнить «Сервер управления»",
            Some("management_server"),
            None,
        ),
        Step {
            kind: ActionType::Check,
            locator: Locator::testid("use-tls"),
            title: "Отметить «Использовать TLS»".into(),
            key: None,
            param: None,
            value: None,
        },
        click_step("save", "Нажать «Сохранить настройки»"),
    ];
    let url = format!("{base}/vm1/product.html");
    let out = execute_steps(
        &b,
        &url,
        &steps,
        &values(&[
            ("hostname", "full-01"),
            ("domain_controller", "10.99.1.10"),
            ("management_server", "10.99.1.20"),
        ]),
    )
    .await
    .unwrap();
    assert!(out.ok, "шаги должны выполниться: {:?}", out.steps);
    assert!(out.steps.iter().all(|s| s.status == StepStatus::Ok));
    let saved = out.saved.unwrap();
    assert_eq!(saved["hostname"], "full-01");
    assert_eq!(saved["domainController"], "10.99.1.10");
    assert_eq!(saved["domain"], "lab.example.local");
    assert_eq!(saved["managementServer"], "10.99.1.20");
    assert_eq!(saved["tls"], true);
    b.close().await;
}

// 9. Ошибка шага: остаток skipped, прогон остановлен.
#[tokio::test]
async fn replay_error_skips_rest() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let steps = vec![
        fill_step("no-such-field", "Заполнить «Нет такого»", None, Some("x")),
        click_step("save", "Нажать «Сохранить настройки»"),
    ];
    let url = format!("{base}/vm1/product.html");
    let out = execute_steps(&b, &url, &steps, &HashMap::new())
        .await
        .unwrap();
    assert!(!out.ok);
    assert_eq!(out.steps[0].status, StepStatus::Error);
    assert!(out.steps[0].error.is_some());
    assert_eq!(out.steps[1].status, StepStatus::Skipped);
    b.close().await;
}

// 10. Отсутствующий параметр подставляется пустым значением.
#[tokio::test]
async fn replay_missing_param_is_empty() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let steps = vec![
        fill_step("hostname", "Заполнить «Имя узла»", Some("hostname"), None),
        click_step("save", "Нажать «Сохранить»"),
    ];
    let url = format!("{base}/vm1/product.html");
    let out = execute_steps(&b, &url, &steps, &HashMap::new())
        .await
        .unwrap();
    assert!(out.ok);
    assert_eq!(out.saved.unwrap()["hostname"], "");
    b.close().await;
}

// 11. Навигация во время записи: запись продолжается на новой странице.
#[tokio::test]
async fn navigation_reenables_recording() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Browser::launch().await.unwrap();
    let base = serve().await;
    let (s, mut rx) = open(&b, &base, "/vm1/product.html").await;
    wait_for(&mut rx, WAIT, |ev| matches!(ev, SessionEvent::Ready { .. })).await;
    s.rec(true).await.unwrap();
    let url = format!("{base}/vm2/product.html");
    s.navigate(&url).await.unwrap();
    wait_for(
        &mut rx,
        WAIT,
        |ev| matches!(ev, SessionEvent::Url { url } if url.contains("/vm2/")),
    )
    .await;
    // даём pump-задаче включить запись на новой странице
    tokio::time::sleep(Duration::from_millis(300)).await;
    focus(&s, "hostname").await;
    s.insert("nav-01").await.unwrap();
    s.tap_key("Tab", "Tab").await.unwrap();
    let a = wait_action(&mut rx).await;
    assert_eq!(a.kind, ActionType::Fill);
    assert_eq!(a.value.as_deref(), Some("nav-01"));
    s.close().await;
    b.close().await;
}
