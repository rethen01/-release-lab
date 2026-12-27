//! Движок выполнения: сценарий → этапы → шаги (порт engine.js прототипа).
//! Этапы ОС/продукта идут через адаптер гипервизора, веб-настройка — через
//! engine::execute_steps на странице продукта. Состояние сохраняется после
//! каждого шага и рассылается подписчикам.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::sync::{Mutex, OnceCell};

use crate::driver;
use crate::store::Store;
use crate::util::now_iso;

const WEB_TYPES: [&str; 6] = ["fill", "click", "check", "uncheck", "select", "press"];

#[derive(Clone)]
pub struct RunEngine {
    pub store: Store,
    pub base_url: String,
    browser: Arc<OnceCell<engine::Browser>>,
    active: Arc<Mutex<HashMap<String, (String, Arc<AtomicBool>)>>>,
}

impl RunEngine {
    pub fn new(store: Store, base_url: String, browser: Arc<OnceCell<engine::Browser>>) -> Self {
        Self {
            store,
            base_url,
            browser,
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn running(&self) -> Vec<String> {
        self.active.lock().await.keys().cloned().collect()
    }

    pub fn product_url(&self, vm_id: &str) -> String {
        format!("{}/product/{}?demo_token={}", self.base_url, vm_id, self.store.issue_demo_token(vm_id))
    }

    async fn browser(&self) -> Result<&engine::Browser, String> {
        self.browser
            .get_or_try_init(|| async {
                engine::Browser::launch()
                    .await
                    .map_err(|e| format!("Chromium не запустился: {e}"))
            })
            .await
    }

    /// Запуск сценария на стенде. Возвращает документ выполнения сразу, работа идёт фоном.
    pub async fn start(&self, b: Value) -> Result<Value, String> {
        let stand_id = b["standId"].as_str().ok_or("нужен standId")?;
        let scenario_id = b["scenarioId"].as_str().ok_or("нужен scenarioId")?;
        // Блокировка регистрации прогона исключает два параллельных запуска на стенде.
        let mut active = self.active.lock().await;
        if active.values().any(|(id, _)| id == stand_id) { return Err("на стенде уже выполняется сценарий".into()); }
        let stand = self
            .store
            .get("stands", stand_id)
            .await
            .ok_or("стенд не найден")?;
        let scenario = self
            .store
            .get("scenarios", scenario_id)
            .await
            .ok_or("сценарий не найден")?;
        crate::api::validate_scenario(&scenario)?;

        let vms: Vec<Value> = stand["vms"].as_array().into_iter().flatten().filter(|v| crate::api::scenario_matches(&scenario, &stand, v)).cloned().collect();
        let vm = if let Some(vm_id) = b["vmId"].as_str() {
            vms.iter().find(|v| v["id"].as_str() == Some(vm_id)).cloned()
        } else {
            vms.iter()
                .find(|v| v["role"] == "collector" && !v["config"]["configured"].as_bool().unwrap_or(false))
                .or_else(|| vms.iter().find(|v| v["role"] == "collector"))
                .or_else(|| vms.first())
                .cloned()
        }
        .ok_or("нет ВМ, совместимой с продуктом и ролью сценария")?;

        let values = b.get("values").cloned().unwrap_or(json!({}));
        if !values.as_object().is_some_and(|o| o.values().all(Value::is_string)) {
            return Err("values должен быть объектом строковых параметров".into());
        }
        crate::osinstall::preflight(&scenario, &values)?;
        let stored_values = crate::api::public_values(&scenario, &values);
        let trigger = b["trigger"].as_str().unwrap_or("ivk").to_string();
        let stages: Vec<Value> = scenario["stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                json!({
                    "id": s["id"], "name": s["name"], "type": s["type"],
                    "status": "pending", "startedAt": Value::Null, "finishedAt": Value::Null,
                    "steps": s["steps"].as_array().unwrap().iter()
                        .map(|x| json!({ "title": x["title"], "status": "pending" }))
                        .collect::<Vec<_>>()
                })
            })
            .collect();

        let run = self
            .store
            .insert(
                "runs",
                json!({
                    "workspaceId": stand["workspaceId"],
                    "standId": stand_id, "scenarioId": scenario_id,
                    "scenarioName": scenario["name"], "standName": stand["name"],
                    "vmId": vm["id"], "vmName": vm["name"],
                    "status": "running", "startedAt": now_iso(), "finishedAt": Value::Null,
                    "trigger": trigger, "values": stored_values, "stages": stages
                }),
            )
            .await;

        self.store
            .update("stands", stand_id, json!({ "status": "running" }))
            .await;
        self.store
            .log(json!({ "level": "info", "source": "run",
                "workspaceId": run["workspaceId"], "standId": stand_id, "runId": run["id"],
                "text": format!("Запуск «{}» на {} · ВМ {}", scenario["name"].as_str().unwrap_or(""), stand["name"].as_str().unwrap_or(""), vm["name"].as_str().unwrap_or("")) }))
            .await;

        let ctl = Arc::new(AtomicBool::new(false));
        active.insert(run["id"].as_str().unwrap().to_string(), (stand_id.into(), ctl.clone()));
        drop(active);

        let eng = self.clone();
        let run_id = run["id"].as_str().unwrap().to_string();
        let run_id_ret = run_id.clone();
        let scenario2 = scenario.clone();
        let stand2 = stand.clone();
        let vm2 = vm.clone();
        let values2 = values.clone();
        tokio::spawn(async move {
            let result = eng
                .execute(&run_id, &scenario2, &stand2, &vm2, &values2, &ctl)
                .await;
            if let Err(e) = result {
                eng.store
                    .update(
                        "runs",
                        &run_id,
                        json!({ "status": "error", "finishedAt": now_iso(), "error": e }),
                    )
                    .await;
                eng.store.update("stands", stand2["id"].as_str().unwrap_or(""), json!({ "status": "error" })).await;
                eng.store.update_with("runs", &run_id, |r| {
                    if let Some(stages) = r["stages"].as_array_mut() {
                        for stage in stages {
                            if stage["status"] == "running" { stage["status"] = json!("error"); stage["finishedAt"] = json!(now_iso()); }
                            else if stage["status"] == "pending" { stage["status"] = json!("skipped"); }
                            if let Some(steps) = stage["steps"].as_array_mut() {
                                for step in steps {
                                    if step["status"] == "pending" { step["status"] = json!("skipped"); }
                                    else if step["status"] == "running" { step["status"] = json!("error"); }
                                }
                            }
                        }
                    }
                }).await;
                eng.store
                    .log(json!({ "level": "error", "source": "run", "standId": stand2["id"], "runId": run_id,
                        "text": format!("Выполнение прервано: {e}") }))
                    .await;
            }
            eng.active.lock().await.remove(&run_id);
        });

        Ok(self.store.get("runs", &run_id_ret).await.unwrap())
    }

    pub async fn cancel(&self, run_id: &str) -> bool {
        match self.active.lock().await.get(run_id) {
            Some((_, ctl)) => {
                ctl.store(true, Ordering::SeqCst);
                self.store
                    .log(json!({ "level": "warn", "source": "run", "runId": run_id, "text": "Получена команда отмены" }))
                    .await;
                true
            }
            None => false,
        }
    }

    async fn patch_stage(&self, run_id: &str, si: usize, patch: Value) {
        self.store
            .update_with("runs", run_id, |run| {
                if let Some(st) = run["stages"].get_mut(si) {
                    if let Some(obj) = patch.as_object() {
                        for (k, v) in obj {
                            st[k] = v.clone();
                        }
                    }
                }
            })
            .await;
    }

    async fn patch_step(&self, run_id: &str, si: usize, i: usize, r: Value) {
        self.store
            .update_with("runs", run_id, |run| {
                if let Some(st) = run["stages"].get_mut(si) {
                    if let Some(step) = st["steps"].get_mut(i) {
                        *step = r;
                    }
                }
            })
            .await;
    }

    async fn mark_rest(&self, run_id: &str, from_stage: usize, status: &str) {
        self.store
            .update_with("runs", run_id, |run| {
                if let Some(stages) = run["stages"].as_array_mut() {
                    for st in stages.iter_mut().skip(from_stage) {
                        st["status"] = json!(status);
                        if let Some(steps) = st["steps"].as_array_mut() {
                            for x in steps.iter_mut() {
                                x["status"] = json!(status);
                            }
                        }
                    }
                }
            })
            .await;
    }

    async fn execute(
        &self,
        run_id: &str,
        scenario: &Value,
        stand: &Value,
        vm: &Value,
        values: &Value,
        ctl: &AtomicBool,
    ) -> Result<(), String> {
        let stages = scenario["stages"].as_array().unwrap();
        let mut failed = false;
        let mut infra = crate::osinstall::SimState::default();

        for (si, stage) in stages.iter().enumerate() {
            if ctl.load(Ordering::SeqCst) {
                self.mark_rest(run_id, si, "skipped").await;
                break;
            }
            self.patch_stage(run_id, si, json!({ "status": "running", "startedAt": now_iso() }))
                .await;
            self.store
                .log(json!({ "level": "info", "source": "run", "standId": stand["id"], "runId": run_id,
                    "text": format!("Этап «{}» начат", stage["name"].as_str().unwrap_or("")) }))
                .await;

            let steps = stage["steps"].as_array().unwrap();
            let is_web = steps
                .iter()
                .any(|s| WEB_TYPES.contains(&s["type"].as_str().unwrap_or("")));
            let stage_ok;

            if is_web {
                let url = self.product_url(vm["id"].as_str().unwrap_or(""));
                let typed: Vec<engine::Step> = serde_json::from_value(stage["steps"].clone())
                    .map_err(|e| format!("некорректные веб-шаги: {e}"))?;
                let vals: HashMap<String, String> = values
                    .as_object()
                    .map(|o| {
                        o.iter()
                            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
                            .collect()
                    })
                    .unwrap_or_default();

                let store = self.store.clone();
                let rid = run_id.to_string();
                let sid = stand["id"].as_str().unwrap_or("").to_string();
                let cb: engine::StepCb = Box::new(move |i, r| {
                    let store = store.clone();
                    let rid = rid.clone();
                    let sid = sid.clone();
                    Box::pin(async move {
                        let status = r.status.as_str();
                        let mut j = json!({ "title": r.title.clone(), "status": status, "ms": r.ms });
                        if let Some(e) = &r.error {
                            j["error"] = json!(e);
                        }
                        if let Some(o) = &r.output {
                            j["output"] = json!(o);
                        }
                        store
                            .update_with("runs", &rid, |run| {
                                if let Some(st) = run["stages"].get_mut(si) {
                                    if let Some(step) = st["steps"].get_mut(i) {
                                        *step = j.clone();
                                    }
                                }
                            })
                            .await;
                        store
                            .log(json!({ "level": if status == "ok" { "info" } else { "error" },
                                "source": "run", "standId": sid, "runId": rid,
                                "text": format!("{} — {}", r.title, if status == "ok" { "ок".to_string() } else { r.error.clone().unwrap_or_default() }) }))
                            .await;
                    })
                });

                let browser = self.browser().await?;
                let res = engine::execute_steps_cancellable(browser, &url, &typed, &vals, Some(cb), Some(ctl))
                    .await
                    .map_err(|e| e.to_string())?;
                // Полная синхронизация результатов (включая skipped) после прогона.
                for (i, r) in res.steps.iter().enumerate() {
                    let mut j = json!({ "title": r.title, "status": r.status.as_str(), "ms": r.ms });
                    if let Some(e) = &r.error {
                        j["error"] = json!(e);
                    }
                    if let Some(o) = &r.output {
                        j["output"] = json!(o);
                    }
                    self.patch_step(run_id, si, i, j).await;
                }
                stage_ok = res.ok;
                if stage_ok && res.saved.is_some() && !ctl.load(Ordering::SeqCst) {
                    let vm_id = vm["id"].as_str().unwrap_or("").to_string();
                    // Конфигурация, сохранённая страницей продукта, переносится в ВМ.
                    let saved = res.saved.clone();
                    self.store
                        .update_with("stands", stand["id"].as_str().unwrap_or(""), |s| {
                            if let Some(vms) = s["vms"].as_array_mut() {
                                for v in vms.iter_mut() {
                                    if v["id"].as_str() == Some(vm_id.as_str()) {
                                        if let Some(cfg) = saved.as_ref().and_then(|v| v.as_object()) {
                                            for (k, val) in cfg {
                                                v["config"][k] = val.clone();
                                            }
                                        }
                                        v["config"]["configured"] = json!(true);
                                    }
                                }
                            }
                        })
                        .await;
                }
            } else {
                let mut ok = true;
                for (i, step) in steps.iter().enumerate() {
                    if ctl.load(Ordering::SeqCst) {
                        self.patch_step(run_id, si, i, json!({ "title": step["title"], "status": "skipped" }))
                            .await;
                        ok = false;
                        break;
                    }
                    self.patch_step(run_id, si, i, json!({ "title": step["title"], "status": "running" }))
                        .await;
                    let r = if step["type"] == "infra" {
                        // Explicit current simulation: do not claim a real hypervisor action.
                        let op = crate::osinstall::resolve_step(step, scenario, values)?;
                        infra.perform(&op, vm["name"].as_str().unwrap_or("vm")).await
                    } else {
                        driver::perform(step["title"].as_str().unwrap_or(""), vm["name"].as_str().unwrap_or("vm")).await
                    };
                    self.patch_step(
                        run_id,
                        si,
                        i,
                        json!({ "title": step["title"], "status": if r.ok { "ok" } else { "error" }, "ms": r.ms, "output": r.output, "simulated": r.simulated }),
                    )
                    .await;
                    self.store
                        .log(json!({ "level": if r.ok { "info" } else { "error" }, "source": "stand", "standId": stand["id"], "runId": run_id,
                            "text": format!("{} — {} ({} мс, симуляция)", step["title"].as_str().unwrap_or(""), if r.ok { "ок" } else { "ошибка" }, r.ms) }))
                        .await;
                    if !r.ok {
                        ok = false;
                        break;
                    }
                }
                stage_ok = ok;
            }

            let cancelled = ctl.load(Ordering::SeqCst);
            self.store.update_with("runs", run_id, |run| {
                if let Some(steps) = run["stages"].get_mut(si).and_then(|stage| stage["steps"].as_array_mut()) {
                    for step in steps { if step["status"] == "pending" { step["status"] = json!("skipped"); } }
                }
            }).await;
            self.patch_stage(
                run_id,
                si,
                json!({ "status": if cancelled { "cancelled" } else if stage_ok { "ok" } else { "error" }, "finishedAt": now_iso() }),
            )
            .await;
            if cancelled { self.mark_rest(run_id, si + 1, "skipped").await; break; }
            if !stage_ok {
                failed = true;
                self.mark_rest(run_id, si + 1, "skipped").await;
                self.store
                    .log(json!({ "level": "error", "source": "run", "standId": stand["id"], "runId": run_id,
                        "text": format!("Этап «{}» завершён с ошибкой", stage["name"].as_str().unwrap_or("")) }))
                    .await;
                break;
            }
        }

        let cancelled = ctl.load(Ordering::SeqCst);
        let status = if cancelled {
            "cancelled"
        } else if failed {
            "error"
        } else {
            "ok"
        };
        self.store
            .update(
                "runs",
                run_id,
                json!({ "status": status, "finishedAt": now_iso() }),
            )
            .await;
        self.store
            .update(
                "stands",
                stand["id"].as_str().unwrap_or(""),
                json!({ "status": if cancelled { "stopped" } else if failed { "error" } else { "ready" } }),
            )
            .await;
        self.store
            .log(json!({ "level": if failed { "error" } else { "info" }, "source": "run",
                "standId": stand["id"], "runId": run_id,
                "text": match status {
                    "ok" => "Выполнение завершено успешно",
                    "cancelled" => "Выполнение отменено",
                    _ => "Выполнение завершено с ошибкой",
                } }))
            .await;
        Ok(())
    }
}