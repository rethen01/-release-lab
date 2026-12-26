//! Воспроизведение: структурированные локаторы, реальные клики по геометрии,
//! подстановка значений без изменения сохранённого сценария.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::browser::Browser;
use crate::cdp::CdpError;
use crate::model::{value_for, ActionType, Step};

const REPLAY_JS: &str = include_str!("../js/replay.js");
const STEP_TIMEOUT: Duration = Duration::from_secs(8);
const NAV_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    Ok,
    Error,
    Skipped,
}

impl StepStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Skipped => "skipped",
        }
    }
}

#[derive(Debug, Clone)]
pub struct StepResult {
    pub title: String,
    pub status: StepStatus,
    pub ms: u64,
    pub error: Option<String>,
    pub output: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ReplayOutcome {
    pub ok: bool,
    pub steps: Vec<StepResult>,
    pub saved: Option<Value>,
}

fn first_line(s: &str) -> String {
    s.split('\n').next().unwrap_or("").to_string()
}

fn output_lines(s: &str) -> String {
    s.split('\n').take(6).collect::<Vec<_>>().join("\n")
}

/// Колбэк живых обновлений: вызывается после каждого шага (номер, результат).
pub type StepCb = Box<dyn Fn(usize, StepResult) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

/// Выполнение веб-шагов на странице продукта. Параметры подставляются из values,
/// сами шаги не меняются. Ошибка шага останавливает прогон, остаток — skipped.
pub async fn execute_steps(
    browser: &Browser,
    url: &str,
    steps: &[Step],
    values: &HashMap<String, String>,
) -> Result<ReplayOutcome, CdpError> {
    execute_steps_with(browser, url, steps, values, None).await
}

pub async fn execute_steps_with(
    browser: &Browser,
    url: &str,
    steps: &[Step],
    values: &HashMap<String, String>,
    on_step: Option<StepCb>,
) -> Result<ReplayOutcome, CdpError> {
    execute_steps_cancellable(browser, url, steps, values, on_step, None).await
}

/// Отмена проверяется между шагами; текущий шаг ограничен STEP_TIMEOUT.
pub async fn execute_steps_cancellable(
    browser: &Browser,
    url: &str,
    steps: &[Step],
    values: &HashMap<String, String>,
    on_step: Option<StepCb>,
    cancel: Option<&AtomicBool>,
) -> Result<ReplayOutcome, CdpError> {
    crate::model::validate_steps(steps).map_err(CdpError::Protocol)?;
    let page = browser.new_page().await?;
    if let Err(e) = page.call("Page.addScriptToEvaluateOnNewDocument", json!({ "source": REPLAY_JS })).await {
        page.close().await;
        return Err(e);
    }

    let mut results: Vec<StepResult> = Vec::new();
    let mut ok = true;

    let nav = async {
        page.navigate(url).await?;
        page.wait_ready(NAV_TIMEOUT).await
    };
    if let Err(e) = nav.await {
        results.push(StepResult {
            title: "Открыть страницу продукта".into(),
            status: StepStatus::Error,
            ms: 0,
            error: Some(first_line(&e.to_string())),
            output: None,
        });
        page.close().await;
        return Ok(ReplayOutcome {
            ok: false,
            steps: results,
            saved: None,
        });
    }

    for (i, s) in steps.iter().enumerate() {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            ok = false;
            results.extend(steps[i..].iter().map(|rest| StepResult {
                title: rest.title.clone(), status: StepStatus::Skipped, ms: 0, error: None, output: None,
            }));
            break;
        }
        let t0 = Instant::now();
        let res = tokio::time::timeout(STEP_TIMEOUT, run_step(&page, s, values)).await;
        let err = match res {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e.to_string()),
            Err(_) => Some(format!("таймаут шага ({} с)", STEP_TIMEOUT.as_secs())),
        };
        match err {
            None => {
                let r = StepResult {
                    title: s.title.clone(),
                    status: StepStatus::Ok,
                    ms: t0.elapsed().as_millis() as u64,
                    error: None,
                    output: None,
                };
                results.push(r.clone());
                if let Some(cb) = &on_step {
                    cb(i, r).await;
                }
            }
            Some(e) => {
                let r = StepResult {
                    title: s.title.clone(),
                    status: StepStatus::Error,
                    ms: t0.elapsed().as_millis() as u64,
                    error: Some(first_line(&e)),
                    output: Some(output_lines(&e)),
                };
                results.push(r.clone());
                if let Some(cb) = &on_step {
                    cb(i, r).await;
                }
                for rest in &steps[i + 1..] {
                    results.push(StepResult {
                        title: rest.title.clone(),
                        status: StepStatus::Skipped,
                        ms: 0,
                        error: None,
                        output: None,
                    });
                }
                ok = false;
                break;
            }
        }
    }

    let saved = page
        .evaluate("window.__rlSavedConfig || null")
        .await
        .ok()
        .filter(|v| !v.is_null());
    page.close().await;
    Ok(ReplayOutcome {
        ok,
        steps: results,
        saved,
    })
}

async fn run_step(
    page: &crate::browser::Page,
    s: &Step,
    values: &HashMap<String, String>,
) -> Result<(), CdpError> {
    let val = value_for(s, values);
    let loc = serde_json::to_string(&s.locator).map_err(|e| CdpError::Protocol(e.to_string()))?;
    let info = page
        .evaluate(&format!("window.__rlReplay.resolve({loc})"))
        .await?;
    if !info["found"].as_bool().unwrap_or(false) {
        return Err(CdpError::Protocol(format!("локатор не найден: {loc}")));
    }
    match s.kind {
        ActionType::Fill => {
            let r = page
                .evaluate(&format!("window.__rlReplay.focusSelect({loc})"))
                .await?;
            if !r["found"].as_bool().unwrap_or(false) {
                return Err(CdpError::Protocol(format!("поле не найдено: {loc}")));
            }
            page.call("Input.insertText", json!({ "text": val }))
                .await?;
        }
        ActionType::Click => {
            click_at(page, &info).await?;
            // Демо-страница сигнализирует о подтверждённой сервером записи;
            // ошибка запроса не должна превращаться в успешный шаг.
            let saved = page.evaluate("window.__rlSavePending ? window.__rlSavePending.then(() => !!window.__rlSavedConfig) : true").await?;
            if saved == false { return Err(CdpError::Protocol("не удалось сохранить конфигурацию".into())); }
        }
        ActionType::Check | ActionType::Uncheck => {
            let want = s.kind == ActionType::Check;
            let checked = info["checked"].as_bool().unwrap_or(false);
            if checked != want {
                click_at(page, &info).await?;
            }
        }
        ActionType::Select => {
            let v = serde_json::to_string(&val).map_err(|e| CdpError::Protocol(e.to_string()))?;
            let r = page
                .evaluate(&format!("window.__rlReplay.setValue({loc}, {v})"))
                .await?;
            if let Some(err) = r.get("error").and_then(|e| e.as_str()) {
                return Err(CdpError::Protocol(err.to_string()));
            }
            if !r["found"].as_bool().unwrap_or(false) {
                return Err(CdpError::Protocol(format!("селект не найден: {loc}")));
            }
        }
        ActionType::Press => {
            page.evaluate(&format!("window.__rlReplay.focus({loc})"))
                .await?;
            let key = s.key.clone().unwrap_or_else(|| "Enter".into());
            let vk = crate::session::vk_for(&key);
            let mut down = json!({
                "type": "rawKeyDown", "key": key, "code": key,
                "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk
            });
            if key == "Enter" {
                down["type"] = json!("keyDown");
                down["text"] = json!("\r");
                down["unmodifiedText"] = json!("\r");
            }
            page.call("Input.dispatchKeyEvent", down).await?;
            page.call(
                "Input.dispatchKeyEvent",
                json!({ "type": "keyUp", "key": key, "code": key, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk }),
            )
            .await?;
        }
    }
    Ok(())
}

async fn click_at(page: &crate::browser::Page, info: &Value) -> Result<(), CdpError> {
    let x = info["x"].as_f64().unwrap_or(0.0);
    let y = info["y"].as_f64().unwrap_or(0.0);
    page.call(
        "Input.dispatchMouseEvent",
        json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": 1 }),
    )
    .await?;
    page.call(
        "Input.dispatchMouseEvent",
        json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "buttons": 0, "clickCount": 1 }),
    )
    .await?;
    Ok(())
}
