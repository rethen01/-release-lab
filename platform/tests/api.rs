//! Проверки платформы: порт api.test.js прототипа + авторизация (фаза 3).
//! Каждый набор поднимает своё приложение на свободном порту с временной SQLite.

use std::sync::Arc;

use platform::{build_router, recorder::RecorderHub, runengine::RunEngine, seed, store::Store, AppState};
use reqwest::{Client, Response, StatusCode};
use serde_json::{json, Value};
use tokio::sync::OnceCell;

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct TestApp {
    base: String,
    client: Client,
    csrf: String,
}

async fn start_app() -> TestApp {
    let dir = std::env::temp_dir().join(format!("rl-platform-test-{}", platform::util::uid("t")));
    let store = Store::open(dir.join("db.sqlite"));
    seed::seed(&store).await;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let browser = Arc::new(OnceCell::new());
    let run = RunEngine::new(store.clone(), base.clone(), browser.clone());
    let hub = RecorderHub::new(browser.clone(), base.clone());
    let app = build_router(AppState { store, run, hub, browser });
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = Client::builder().cookie_store(true).build().unwrap();
    let r = client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({ "name": "ivk", "password": "ivk-lab-24" }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "вход ivk должен работать");
    let v: Value = r.json().await.unwrap();
    let csrf = v["csrf"].as_str().unwrap().to_string();
    TestApp { base, client, csrf }
}

impl TestApp {
    async fn get(&self, p: &str) -> Value {
        let r = self.client.get(format!("{}{}", self.base, p)).send().await.unwrap();
        assert!(r.status().is_success(), "GET {p} → {}", r.status());
        r.json().await.unwrap()
    }

    async fn post(&self, p: &str, b: Value) -> Response {
        self.client
            .post(format!("{}{}", self.base, p))
            .header("x-csrf-token", &self.csrf)
            .json(&b)
            .send()
            .await
            .unwrap()
    }

    async fn patch(&self, p: &str, b: Value) -> Response {
        self.client
            .patch(format!("{}{}", self.base, p))
            .header("x-csrf-token", &self.csrf)
            .json(&b)
            .send()
            .await
            .unwrap()
    }

    async fn post_ok(&self, p: &str, b: Value) -> Value {
        let r = self.post(p, b).await;
        assert!(r.status().is_success(), "POST {p} → {}", r.status());
        r.json().await.unwrap()
    }

    async fn wait_run(&self, id: &str, tries: usize) -> Value {
        let mut final_run = json!({});
        for _ in 0..tries {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            final_run = self.get(&format!("/api/runs/{id}")).await;
            if final_run["status"] != "running" {
                break;
            }
        }
        final_run
    }
}

/// Порт api.test.js: данные, стенды, сценарии, выполнения настоящим Chromium, журнал.
#[tokio::test]
async fn api_parity() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = start_app().await;

    // 1. Начальные данные
    let boot = app.get("/api/bootstrap").await;
    assert_eq!(boot["workspaces"].as_array().unwrap().len(), 2, "два пространства");
    assert_eq!(boot["stands"].as_array().unwrap().len(), 4, "четыре стенда");
    assert!(
        boot["stands"].as_array().unwrap().iter().any(|s| s["vms"].as_array().unwrap().len() == 3 && s["links"].as_array().unwrap().len() == 2),
        "есть стенд из трёх ВМ со связями"
    );
    assert!(boot["runs"].as_array().unwrap().iter().any(|r| r["status"] == "error"), "в истории есть выполнение с ошибкой");
    assert!(boot["scenarios"].as_array().unwrap().iter().all(|s| !s["stages"].as_array().unwrap().is_empty()), "у каждого сценария есть этапы");

    // 2. Создание стенда
    let lab = boot["workspaces"].as_array().unwrap().iter().find(|w| w["kind"] == "lab").unwrap().clone();
    let stand = app.post_ok("/api/stands", json!({ "name": "test-stand", "workspaceId": lab["id"], "vmCount": 2, "note": "создан тестом" })).await;
    let vms = stand["vms"].as_array().unwrap();
    assert_eq!(vms.len(), 2, "созданы две ВМ");
    assert_eq!(vms[0]["role"], "mgmt");
    assert_eq!(vms[1]["role"], "collector");
    assert_eq!(stand["links"].as_array().unwrap().len(), 1, "связь коллектора с сервером управления");

    // 3. Сценарий и запуск (веб-шаги — настоящим Chromium)
    let sc = boot["scenarios"].as_array().unwrap().iter().find(|s| s["name"] == "Первичная настройка коллектора").unwrap().clone();
    let vm_id = vms[1]["id"].as_str().unwrap().to_string();
    let before = app.get(&format!("/api/vm/{vm_id}/config")).await;
    assert_eq!(before["configured"], false, "новая ВМ ещё не настроена");
    let run = app.post_ok("/api/runs", json!({
        "standId": stand["id"], "scenarioId": sc["id"], "vmId": vm_id,
        "values": { "hostname": "test-collector", "domain_controller": "10.99.1.10", "management_server": "10.99.1.20", "admin_password": "secret" }
    })).await;
    assert_eq!(run["status"], "running", "выполнение запущено");
    let final_run = app.wait_run(run["id"].as_str().unwrap(), 60).await;
    assert_eq!(final_run["status"], "ok", "выполнение завершилось успешно: {}", final_run["status"]);
    assert!(final_run["values"].get("admin_password").is_none());
    assert!(run["values"].get("admin_password").is_none());
    assert!(final_run["stages"][0]["steps"].as_array().unwrap().iter().all(|s| s["status"] == "ok"), "все веб-шаги выполнены");
    let after = app.get(&format!("/api/vm/{vm_id}/config")).await;
    assert_eq!(after["hostname"], "test-collector", "конфигурация ВМ изменена");
    assert_eq!(after["domainController"], "10.99.1.10", "подставлено значение параметра");
    assert_eq!(after["configured"], true, "ВМ отмечена как настроенная");
    let stored = app.get(&format!("/api/scenarios/{}", sc["id"].as_str().unwrap())).await;
    let secret_param = stored["params"].as_array().unwrap().iter().find(|p| p["secret"] == true).unwrap();
    assert_eq!(secret_param["example"], "", "секретный параметр не хранит пример");
    assert!(
        !stored["stages"].as_array().unwrap().iter().any(|st| st["steps"].as_array().unwrap().iter().any(|x| x["value"] == "secret")),
        "пароль не попал в шаги сценария"
    );

    // 4. Ошибки и журнал
    let logs = app.get("/api/logs?limit=50").await;
    assert!(logs.as_array().unwrap().iter().any(|l| l["source"] == "run"), "движок пишет журнал");
    let bad = app.post("/api/runs", json!({ "standId": "нет-такого", "scenarioId": sc["id"] })).await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST, "запуск на несуществующем стенде отклонён");

    // 5. Полный сценарий с этапами ОС и продукта
    let full = boot["scenarios"].as_array().unwrap().iter().find(|s| s["name"] == "Чистая установка PAM").unwrap().clone();
    let run2 = app.post_ok("/api/runs", json!({
        "standId": stand["id"], "scenarioId": full["id"], "vmId": vm_id,
        "values": { "hostname": "full-01", "domain_controller": "10.99.1.10", "management_server": "10.99.1.20" }
    })).await;
    let f2 = app.wait_run(run2["id"].as_str().unwrap(), 90).await;
    assert_eq!(f2["status"], "ok", "сценарий из трёх этапов выполнен: {}", f2["status"]);
    let names: Vec<&str> = f2["stages"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names.join(" → "), "Установка ОС → Установка продукта → Первоначальная настройка", "порядок этапов сохранён");
    assert!(f2["stages"][0]["steps"].as_array().unwrap().iter().all(|s| s["output"].as_str().map(|o| !o.is_empty()).unwrap_or(false) && s["ms"].as_u64().unwrap_or(0) > 0), "у шагов гипервизора есть вывод и длительность");

    // 6. Интеграции и пространства
    let ints = app.get(&format!("/api/integrations?workspaceId={}", lab["id"].as_str().unwrap())).await;
    let grafana = ints.as_array().unwrap().iter().find(|i| i["kind"] == "grafana").unwrap().clone();
    let tested = app.post_ok(&format!("/api/integrations/{}/test", grafana["id"].as_str().unwrap()), json!({})).await;
    assert_eq!(tested["ok"], false, "проверка пустого адреса сообщает об ошибке");
    app.patch(&format!("/api/integrations/{}", grafana["id"].as_str().unwrap()), json!({ "url": "https://grafana.lab.local/d/stands" })).await;
    let tested2 = app.post_ok(&format!("/api/integrations/{}/test", grafana["id"].as_str().unwrap()), json!({})).await;
    assert_eq!(tested2["ok"], true, "после указания адреса проверка проходит");
    let acc = boot["workspaces"].as_array().unwrap().iter().find(|w| w["kind"] == "acceptance").unwrap().clone();
    let mut members = acc["members"].as_array().unwrap().clone();
    members.push(json!({ "name": "test.user", "role": "viewer" }));
    app.patch(&format!("/api/workspaces/{}", acc["id"].as_str().unwrap()), json!({ "members": members })).await;
    let wss = app.get("/api/workspaces").await;
    let acc2 = wss.as_array().unwrap().iter().find(|w| w["id"] == acc["id"]).unwrap();
    assert!(acc2["members"].as_array().unwrap().iter().any(|m| m["name"] == "test.user" && m["role"] == "viewer"), "участник добавлен с правами просмотра");

    // Доступ к демо-ВМ и исходнику рекордера требует авторизацию.
    let anon = Client::new();
    let prod = anon.get(format!("{}/product/{}", app.base, vm_id)).send().await.unwrap();
    assert_eq!(prod.status(), StatusCode::FORBIDDEN);
    let prod = app.client.get(format!("{}/product/{}", app.base, vm_id)).send().await.unwrap();
    assert_eq!(prod.status(), StatusCode::OK);
    assert!(prod.text().await.unwrap().contains("data-testid=\"hostname\""));
    let src = anon.get(format!("{}/recorder/source", app.base)).send().await.unwrap();
    assert_eq!(src.status(), StatusCode::UNAUTHORIZED);
    let src = app.client.get(format!("{}/recorder/source", app.base)).send().await.unwrap();
    assert_eq!(src.status(), StatusCode::OK);
    assert!(src.text().await.unwrap().contains("__rlRecord"));
}

/// Фаза 3: вход, сессии, CSRF, роли, смена пароля.
#[tokio::test]
async fn auth_and_roles() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = start_app().await;

    // Неверный пароль.
    let anon = Client::builder().cookie_store(true).build().unwrap();
    let bad = anon.post(format!("{}/api/auth/login", app.base)).json(&json!({ "name": "ivk", "password": "неверный" })).send().await.unwrap();
    assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);

    // Без сессии API закрыт.
    let no_cookie = Client::new();
    let r = no_cookie.get(format!("{}/api/bootstrap", app.base)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

    // Мутация без CSRF-токена отклоняется.
    let no_csrf = app.client.post(format!("{}/api/stands", app.base)).json(&json!({ "name": "x", "workspaceId": "ws_lab" })).send().await.unwrap();
    assert_eq!(no_csrf.status(), StatusCode::FORBIDDEN);

    // Viewer не может создавать стенды.
    let boot = app.get("/api/bootstrap").await;
    let acc = boot["workspaces"].as_array().unwrap().iter().find(|w| w["kind"] == "acceptance").unwrap().clone();
    let mut members = acc["members"].as_array().unwrap().clone();
    for m in members.iter_mut() {
        if m["name"] == "m.sidorova" {
            m["role"] = json!("viewer");
        }
    }
    app.patch(&format!("/api/workspaces/{}", acc["id"].as_str().unwrap()), json!({ "members": members })).await;

    let viewer = Client::builder().cookie_store(true).build().unwrap();
    let login = viewer.post(format!("{}/api/auth/login", app.base)).json(&json!({ "name": "m.sidorova", "password": "sidorova-lab-24" })).send().await.unwrap();
    assert!(login.status().is_success());
    let me: Value = login.json().await.unwrap();
    let vcsrf = me["csrf"].as_str().unwrap().to_string();
    let denied = viewer.post(format!("{}/api/stands", app.base)).header("x-csrf-token", &vcsrf).json(&json!({ "name": "viewer-stand", "workspaceId": acc["id"] })).send().await.unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN, "viewer не создаёт стенды");
    let vboot: Value = viewer.get(format!("{}/api/bootstrap", app.base)).send().await.unwrap().json().await.unwrap();
    assert_eq!(vboot["workspaces"].as_array().unwrap().len(), 1, "viewer видит только своё пространство");

    // Смена пароля.
    let petrov = Client::builder().cookie_store(true).build().unwrap();
    let login = petrov.post(format!("{}/api/auth/login", app.base)).json(&json!({ "name": "a.petrov", "password": "petrov-lab-24" })).send().await.unwrap();
    let me: Value = login.json().await.unwrap();
    let pcsrf = me["csrf"].as_str().unwrap().to_string();
    let ch = petrov.post(format!("{}/api/auth/password", app.base)).header("x-csrf-token", &pcsrf).json(&json!({ "current": "petrov-lab-24", "next": "new-pass-123" })).send().await.unwrap();
    assert!(ch.status().is_success(), "смена пароля работает");
    let relogin = petrov.post(format!("{}/api/auth/login", app.base)).json(&json!({ "name": "a.petrov", "password": "new-pass-123" })).send().await.unwrap();
    assert!(relogin.status().is_success(), "вход с новым паролем");
}

#[tokio::test]
async fn regression_workspace_access_and_input_validation() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = start_app().await;
    let boot = app.get("/api/bootstrap").await;
    let lab = boot["workspaces"].as_array().unwrap().iter().find(|w| w["kind"] == "lab").unwrap();
    let acc = boot["workspaces"].as_array().unwrap().iter().find(|w| w["kind"] == "acceptance").unwrap();
    let lab_stand = boot["stands"].as_array().unwrap().iter().find(|s| s["workspaceId"] == lab["id"]).unwrap();
    let acc_stand = boot["stands"].as_array().unwrap().iter().find(|s| s["workspaceId"] == acc["id"]).unwrap();
    let lab_scenario = boot["scenarios"].as_array().unwrap().iter().find(|s| s["workspaceId"] == lab["id"]).unwrap();
    let acc_scenario = boot["scenarios"].as_array().unwrap().iter().find(|s| s["workspaceId"] == acc["id"]).unwrap();
    let vm_id = lab_stand["vms"][0]["id"].as_str().unwrap();
    let editor = Client::builder().cookie_store(true).build().unwrap();
    let login: Value = editor.post(format!("{}/api/auth/login", app.base)).json(&json!({"name":"a.petrov","password":"petrov-lab-24"})).send().await.unwrap().json().await.unwrap();
    let csrf = login["csrf"].as_str().unwrap();
    let r = editor.patch(format!("{}/api/workspaces/{}", app.base, acc["id"].as_str().unwrap()))
        .header("x-csrf-token", csrf).json(&json!({"members":[{"name":"a.petrov","role":"owner"}]})).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = editor.post(format!("{}/api/runs", app.base)).header("x-csrf-token", csrf)
        .json(&json!({"standId":acc_stand["id"],"scenarioId":lab_scenario["id"]})).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = editor.post(format!("{}/api/runs", app.base)).header("x-csrf-token", csrf)
        .json(&json!({"standId":acc_stand["id"],"scenarioId":acc_scenario["id"],"workspaceId":lab["id"]})).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = editor.get(format!("{}/api/vm/{vm_id}/config", app.base)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let r = Client::new().post(format!("{}/api/vm/{vm_id}/config", app.base)).json(&json!({"hostname":"unauthorized"})).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = app.client.post(format!("{}/api/vm/{vm_id}/config", app.base)).json(&json!({"hostname":"no-csrf"})).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = app.patch(&format!("/api/scenarios/{}", lab_scenario["id"].as_str().unwrap()), json!({"workspaceId":acc["id"]})).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = app.patch(&format!("/api/scenarios/{}", lab_scenario["id"].as_str().unwrap()), json!({"stages":null})).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let r = app.post("/api/scenarios", json!({"workspaceId":lab["id"],"name":"broken","stages":[{"id":"st","name":"broken","type":"config","steps":[{"title":"bad","type":"fill"}]}]})).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let name = "</script><img src=x onerror=alert(1)>";
    let r = app.post_ok(&format!("/api/vm/{vm_id}/config"), json!({"hostname":name})).await;
    assert_eq!(r["hostname"], name);
    let html = app.client.get(format!("{}/product/{vm_id}", app.base)).send().await.unwrap().text().await.unwrap();
    assert!(!html.contains(name));
    assert!(html.contains("\\u003c/script\\u003e"));
}

/// A+B: custom product/environment and role-aware scenario targeting.
#[tokio::test]
async fn workspace_ab_role_and_pipeline_contract() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = start_app().await;
    let ws = app.post_ok("/api/workspaces", json!({"name":"Prod-like","product":"Atlas","kind":"acceptance"})).await;
    let stand = app.post_ok("/api/stands", json!({"workspaceId":ws["id"],"name":"Atlas cluster","product":"Atlas","version":"1.0","vms":[{"name":"master-01","role":"master"},{"name":"worker-01","role":"worker"},{"name":"storage-01","role":"storage"}]})).await;
    assert_eq!(stand["product"], "Atlas");
    assert_eq!(stand["vms"].as_array().unwrap().len(), 3);
    assert_eq!(stand["links"].as_array().unwrap().len(), 1);
    let node = app.post_ok(&format!("/api/stands/{}/vms", stand["id"].as_str().unwrap()), json!({"name":"worker-02","role":"worker"})).await;
    assert_eq!(node["role"], "worker");
    let sc = app.post_ok("/api/scenarios", json!({"workspaceId":ws["id"],"product":"Atlas","name":"master setup","allowedRoles":["master"],"params":[],"stages":[{"id":"st1","type":"os","name":"OS","steps":[{"type":"hv","title":"Подтвердить установку в консоли"}]}]})).await;
    let worker_id = stand["vms"][1]["id"].as_str().unwrap();
    let rejected = app.post("/api/runs", json!({"standId":stand["id"],"scenarioId":sc["id"],"vmId":worker_id,"values":{}})).await;
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    let master_id = stand["vms"][0]["id"].as_str().unwrap();
    let run = app.post_ok("/api/runs", json!({"standId":stand["id"],"scenarioId":sc["id"],"vmId":master_id,"values":{}})).await;
    assert_eq!(app.wait_run(run["id"].as_str().unwrap(), 25).await["status"], "ok");
    let pipeline = app.post_ok("/api/pipelines", json!({"workspaceId":ws["id"],"name":"Atlas release", "steps":[{"scenarioId":sc["id"],"role":"master"}]})).await;
    assert_eq!(pipeline["steps"][0]["role"], "master");
    let pl = app.get("/api/pipelines").await;
    assert!(pl.as_array().unwrap().iter().any(|p| p["id"] == pipeline["id"]));
    let bad = app.patch(&format!("/api/scenarios/{}",sc["id"].as_str().unwrap()),json!({"allowedRoles":[]})).await;
    assert_eq!(bad.status(),StatusCode::BAD_REQUEST);
}

/// Typed OS steps are stored and executed by the existing RunEngine in explicit simulation.
#[tokio::test]
async fn os_install_builder_contract() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = start_app().await;
    let boot = app.get("/api/bootstrap").await;
    assert!(boot["infraOperations"].as_array().unwrap().iter().any(|o| o["id"]=="wait_screen"));
    let ws = app.post_ok("/api/workspaces",json!({"name":"OS test","product":"Atlas","kind":"lab"})).await;
    let stand = app.post_ok("/api/stands",json!({"workspaceId":ws["id"],"name":"OS group","product":"Atlas","vms":[{"name":"master","role":"master"}]})).await;
    let step = |operation:&str,args:Value| json!({"type":"infra","title":operation,"operation":operation,"args":args});
    let steps = vec![
        step("create_vm",json!({"node":"pve","storage":"local-lvm","bridge":"vmbr0","cpu":"2","ram_mb":"4096","disk_gb":"32"})),
        step("attach_iso",json!({"iso":{"param":"iso"}})),
        step("start_vm",json!({})),
        step("wait_screen",json!({"expected":"Install","timeout_s":"60"})),
        step("send_key",json!({"key":"Enter"})),
        step("wait_screen",json!({"expected":"Confirm","timeout_s":"60"})),
        step("send_key",json!({"key":"Enter"})),
        step("wait_install",json!({"expected":"Done","timeout_s":"1800"})),
        step("boot_disk",json!({})),
        step("wait_login",json!({"expected":"login:","timeout_s":"120"})),
        step("get_ip",json!({"timeout_s":"60"})),
        step("check_tcp",json!({"port":"22","timeout_s":"30"})),
        step("snapshot",json!({"snapshot":"os-installed"})),
    ];
    let sc = app.post_ok("/api/scenarios",json!({"name":"OS clean","workspaceId":ws["id"],"product":"Atlas","allowedRoles":["master"],"params":[{"key":"iso","label":"ISO","example":"local:iso/os.iso","secret":false}],"stages":[{"id":"st_os","type":"os","name":"OS","steps":steps}]})).await;
    let invalid = app.post("/api/runs",json!({"standId":stand["id"],"vmId":stand["vms"][0]["id"],"scenarioId":sc["id"],"values":{"iso":"bad"}})).await;
    assert_eq!(invalid.status(),StatusCode::BAD_REQUEST);
    let run = app.post_ok("/api/runs",json!({"standId":stand["id"],"vmId":stand["vms"][0]["id"],"scenarioId":sc["id"],"values":{"iso":"local:iso/os.iso"}})).await;
    let finished = app.wait_run(run["id"].as_str().unwrap(),40).await;
    assert_eq!(finished["status"],"ok");
    let results=finished["stages"][0]["steps"].as_array().unwrap();
    assert_eq!(results.len(),13);
    assert!(results.iter().all(|s|s["status"]=="ok"&&s["simulated"]==true));
    assert!(results[4]["output"].as_str().unwrap().contains("Enter"));
    assert!(results[12]["output"].as_str().unwrap().contains("os-installed"));

    let bad_sc=app.post_ok("/api/scenarios",json!({"name":"Bad order","workspaceId":ws["id"],"product":"Atlas","params":[],"stages":[{"id":"st_os","type":"os","name":"OS","steps":[step("send_key",json!({"key":"Enter"})),step("snapshot",json!({"snapshot":"bad"}))]}]})).await;
    let run=app.post_ok("/api/runs",json!({"standId":stand["id"],"vmId":stand["vms"][0]["id"],"scenarioId":bad_sc["id"],"values":{}})).await;
    let finished=app.wait_run(run["id"].as_str().unwrap(),20).await;
    assert_eq!(finished["status"],"error");
    assert_eq!(finished["stages"][0]["steps"][1]["status"],"skipped");
}


#[cfg(unix)]
#[tokio::test]
async fn pve_settings_are_private() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let app = start_app().await;
    let path = "/api/pve-lab/config";
    let blank=app.get(path).await;
    assert_eq!(blank["configured"],false);
    assert_eq!(app.client.get(format!("{}/api/pve-lab/inventory", app.base)).send().await.unwrap().status(),StatusCode::BAD_REQUEST);
    let params=json!({"url":"https://localhost:8006","tokenId":"rl@pve!lab","tokenSecret":"only-owner-secret","vmids":[400],"tlsMode":"system"});
    let anon=Client::new();
    assert_eq!(anon.get(format!("{}{path}",app.base)).send().await.unwrap().status(),StatusCode::UNAUTHORIZED);
    assert_eq!(app.client.post(format!("{}{path}",app.base)).json(&params).send().await.unwrap().status(),StatusCode::FORBIDDEN);
    let saved=app.post_ok(path,params.clone()).await;
    assert_eq!(saved["configured"],true);
    assert_eq!(saved["tokenId"],"rl@pve!lab");
    assert!(!saved.to_string().contains("only-owner-secret"));
    assert_eq!(app.get(path).await,saved);
    let editor=Client::builder().cookie_store(true).build().unwrap();
    let login:Value=editor.post(format!("{}/api/auth/login",app.base)).json(&json!({"name":"a.petrov","password":"petrov-lab-24"})).send().await.unwrap().json().await.unwrap();
    let csrf=login["csrf"].as_str().unwrap();
    let private:Value=editor.get(format!("{}{path}",app.base)).send().await.unwrap().json().await.unwrap();
    assert_eq!(private["configured"],false);
    let mut other=params.clone();other["tokenId"]=json!("editor@pve!lab");other["tokenSecret"]=json!("editor-secret");other["vmids"]=json!([401]);
    let r=editor.post(format!("{}{path}",app.base)).header("x-csrf-token",csrf).json(&other).send().await.unwrap();
    assert!(r.status().is_success());
    let view:Value=r.json().await.unwrap();assert!(!view.to_string().contains("editor-secret"));
    assert_eq!(view["vmids"],json!([401]));
    assert_eq!(app.get(path).await,saved);
    // A formerly authorized editor who is reduced to viewer cannot read or use the private connection.
    let r=app.patch("/api/workspaces/ws_acc",json!({"members":[{"name":"ivk","role":"owner"},{"name":"a.petrov","role":"viewer"},{"name":"m.sidorova","role":"editor"}]})).await;
    assert!(r.status().is_success());
    for ep in [path,"/api/pve-lab/inventory"] {
        assert_eq!(editor.get(format!("{}{ep}",app.base)).send().await.unwrap().status(),StatusCode::FORBIDDEN);
    }
    assert_eq!(editor.post(format!("{}{path}",app.base)).header("x-csrf-token",csrf).json(&other).send().await.unwrap().status(),StatusCode::FORBIDDEN);
    assert_eq!(editor.post(format!("{}/api/pve-lab/experiment",app.base)).header("x-csrf-token",csrf).json(&json!({"action":"capture","vmid":401})).send().await.unwrap().status(),StatusCode::FORBIDDEN);
}

#[cfg(unix)]
#[tokio::test]
async fn pve_settings_real_https_contract() {
    use std::{io::{BufRead, BufReader}, process::{Command, Stdio}};
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Test only against a fresh loopback HTTPS fixture, never a user's hypervisor.
    let mut fixture=Command::new("/usr/bin/python3")
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/test_pve_connection.py"))
        .arg("--serve").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut line=String::new();
    let mut stdout=BufReader::new(fixture.stdout.take().unwrap());
    assert!(stdout.read_line(&mut line).unwrap()>0,"HTTPS fixture failed");
    let values:Value=serde_json::from_str(&line).unwrap();
    let app=start_app().await;
    let settings=json!({"url":values["url"],"tokenId":"test@pve!api","tokenSecret":"fixture-secret",
        "vmids":[400,401],"tlsMode":"custom","caPem":values["ca"]});
    let result=app.post_ok("/api/pve-lab/config",settings).await;
    assert!(!result.to_string().contains("fixture-secret"));
    assert_eq!(result["hasCa"],true);
    let list=app.get("/api/pve-lab/inventory").await;
    assert_eq!(list["version"],"fixture-9");
    assert_eq!(list["connected"],true);
    assert_eq!(list["tlsVerified"],true);
    assert_eq!(list["vms"].as_array().unwrap().len(),1);
    assert_eq!(list["vms"][0]["vmid"],400);
    assert_eq!(list["missingVmids"],json!([401]));
    assert!(!list.to_string().contains("fixture-secret"));
    drop(fixture.stdin.take());
    assert!(fixture.wait().unwrap().success());
}
