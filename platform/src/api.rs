//! REST API платформы — порт api.js прототипа + авторизация (фаза 3).
//! Маршруты и формы ответов совпадают с прототипом, чтобы UI работал без переделок.

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::auth::{self, Session};
use crate::{driver, seed, AppState};

fn j(code: StatusCode, v: Value) -> Response {
    (code, Json(v)).into_response()
}
fn ok(v: Value) -> Response {
    j(StatusCode::OK, v)
}
fn created(v: Value) -> Response {
    j(StatusCode::CREATED, v)
}
fn err(code: StatusCode, msg: &str) -> Response {
    j(code, json!({ "error": msg }))
}
fn not_found() -> Response {
    err(StatusCode::NOT_FOUND, "не найдено")
}
fn forbidden() -> Response {
    err(StatusCode::FORBIDDEN, "недостаточно прав")
}

fn qs<'a>(q: &'a HashMap<String, String>, k: &str) -> Option<&'a str> {
    q.get(k).map(|s| s.as_str()).filter(|s| !s.is_empty())
}

pub(crate) async fn visible_ws(st: &AppState, sess: &Session) -> Vec<String> {
    st.store
        .list("workspaces", &[])
        .await
        .into_iter()
        .filter(|w| auth::role_in(w, &sess.name).is_some())
        .map(|w| w["id"].as_str().unwrap_or("").to_string())
        .collect()
}

pub(crate) async fn role_in_ws(st: &AppState, sess: &Session, ws_id: &str) -> Option<String> {
    let w = st.store.get("workspaces", ws_id).await?;
    auth::role_in(&w, &sess.name)
}

fn in_visible(row: &Value, visible: &[String]) -> bool {
    match row["workspaceId"].as_str() {
        Some(id) => visible.iter().any(|v| v == id),
        None => false,
    }
}

/// Разрешены только документированные поля, а не произвольное слияние JSON в БД.
fn patch_fields(b: &Value, allowed: &[&str]) -> bool {
    b.as_object().is_some_and(|o| o.keys().all(|k| allowed.contains(&k.as_str())))
}

pub(crate) async fn log_visible(st: &AppState, row: &Value, visible: &[String]) -> bool {
    if row["workspaceId"].as_str().is_some() { return in_visible(row, visible); }
    // Совместимость с журналами, созданными до фикса workspaceId.
    if let Some(id) = row["runId"].as_str() {
        return st.store.get("runs", id).await.is_some_and(|r| in_visible(&r, visible));
    }
    if let Some(id) = row["standId"].as_str() {
        return st.store.get("stands", id).await.is_some_and(|r| in_visible(&r, visible));
    }
    // Глобальные системные сообщения не содержат данных пространств или учёток.
    row["source"] == "platform"
}

pub(crate) fn public_values(scenario: &Value, values: &Value) -> Value {
    let mut out = serde_json::Map::new();
    if let Some(params) = scenario["params"].as_array() {
        for p in params {
            if let Some(key) = p["key"].as_str() {
                let lower = key.to_ascii_lowercase();
                let secret = p["secret"].as_bool().unwrap_or(true)
                    || ["password", "passwd", "secret", "token"].iter().any(|k| lower.contains(*k));
                if !secret {
                    if let Some(value) = values.get(key) { out.insert(key.into(), value.clone()); }
                }
            }
        }
    }
    Value::Object(out)
}

pub(crate) async fn public_run(st: &AppState, mut run: Value) -> Value {
    let scenario = match run["scenarioId"].as_str() {
        Some(id) => st.store.get("scenarios", id).await.unwrap_or(Value::Null),
        None => Value::Null,
    };
    run["values"] = public_values(&scenario, &run["values"]);
    run
}

fn valid_label(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 120 && !s.chars().any(char::is_control))
}

pub(crate) fn scenario_matches(sc: &Value, stand: &Value, vm: &Value) -> bool {
    let product_ok = sc["product"].as_str().map_or(true, |p| p == stand["product"].as_str().unwrap_or("PAM"));
    let role_ok = sc.get("allowedRoles").map_or(true, |roles| {
        roles.as_array().is_some_and(|r| r.iter().any(|role| role.as_str() == Some("*") || role == &vm["role"]))
    });
    product_ok && role_ok
}

pub(crate) fn validate_scenario(sc: &Value) -> Result<(), String> {
    if let Some(roles) = sc.get("allowedRoles") {
        let Some(roles) = roles.as_array() else { return Err("allowedRoles должен быть массивом".into()); };
        if roles.is_empty() || roles.len() > 32 || !roles.iter().all(valid_label) {
            return Err("нужны допустимые роли узлов (или *)".into());
        }
    }
    if sc.get("product").is_some() && !valid_label(&sc["product"]) { return Err("неверный продукт".into()); }

    let params = sc["params"].as_array().ok_or("params должен быть массивом")?;
    let mut keys = std::collections::HashSet::new();
    for p in params {
        let key = p["key"].as_str().filter(|k| !k.trim().is_empty()).ok_or("пустой ключ параметра")?;
        if !keys.insert(key) || !p["label"].is_string() || !p["example"].is_string() || !p["secret"].is_boolean() {
            return Err("некорректный или повторяющийся параметр".into());
        }
    }
    let stages = sc["stages"].as_array().filter(|x| !x.is_empty()).ok_or("нужен хотя бы один этап")?;
    for stage in stages {
        if !stage["id"].is_string() || !stage["name"].is_string() || !stage["type"].is_string() {
            return Err("этап должен содержать id, name и type".into());
        }
        let steps = stage["steps"].as_array().filter(|x| !x.is_empty()).ok_or("нужен хотя бы один шаг этапа")?;
        if steps.iter().all(|s| s["type"] == "infra") {
            if steps.len() > 64 { return Err("слишком много инфраструктурных шагов".into()); }
            for step in steps { crate::osinstall::validate_step(step, params)?; }
            continue;
        }
        if steps.iter().any(|s| s["type"] == "infra") { return Err("инфраструктурные и веб-шаги разделите по этапам".into()); }
        let hv = steps.iter().all(|s| s["type"] == "hv" && s["title"].is_string());
        if hv { continue; }
        let typed: Vec<engine::Step> = serde_json::from_value(stage["steps"].clone())
            .map_err(|e| format!("некорректные веб-шаги: {e}"))?;
        engine::validate_steps(&typed)?;
        if typed.iter().filter_map(|s| s.param.as_deref()).any(|p| !keys.contains(p)) {
            return Err("шаг ссылается на необъявленный параметр".into());
        }
    }
    Ok(())
}

fn clear_secret_examples(sc: &mut Value) {
    if let Some(params) = sc.get_mut("params").and_then(Value::as_array_mut) {
        for p in params {
            if p["secret"] == true { p["example"] = json!(""); }
        }
    }
}

fn sort_runs_desc(rows: &mut [Value]) {
    rows.sort_by(|a, b| {
        b["startedAt"]
            .as_str()
            .unwrap_or("")
            .cmp(a["startedAt"].as_str().unwrap_or(""))
    });
}

pub async fn find_vm(st: &AppState, vm_id: &str) -> Option<(Value, Value)> {
    for stand in st.store.list("stands", &[]).await {
        let vm = stand["vms"]
            .as_array()
            .and_then(|vms| vms.iter().find(|v| v["id"].as_str() == Some(vm_id)))
            .cloned();
        if let Some(vm) = vm {
            return Some((stand, vm));
        }
    }
    None
}

// ── авторизация: middleware ──────────────────────────────────────────────────

pub async fn auth_mw(State(st): State<AppState>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    let protected = path.starts_with("/api/")
        || path.starts_with("/recorder/")
        || path == "/events"
        || path == "/ws";
    if !protected {
        return next.run(req).await;
    }
    // Запись демо-ВМ отдельно проверяет scoped token или сессию + CSRF в обработчике.
    let exempt = path == "/api/auth/login"
        || (method == Method::POST && path.starts_with("/api/vm/") && path.ends_with("/config"));
    if exempt {
        return next.run(req).await;
    }
    // Защита WebSocket от cross-site WebSocket hijacking. Клиенты без Origin
    // (например, тесты/CLI) всё равно обязаны предъявить сессию.
    if matches!(path.as_str(), "/ws" | "/recorder/ws") {
        if let Some(origin) = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            let authority = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://"));
            let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok());
            if authority.is_none() || authority != host { return forbidden(); }
        }
    }
    let sid = auth::sid_from_cookie(req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()));
    let sess = match sid {
        Some(s) => auth::session_user(&st.store, &s).await,
        None => None,
    };
    let Some(sess) = sess else {
        return err(StatusCode::UNAUTHORIZED, "нужен вход");
    };
    if matches!(method, Method::POST | Method::PATCH | Method::PUT | Method::DELETE) {
        let csrf = req
            .headers()
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if csrf != sess.csrf {
            return err(StatusCode::FORBIDDEN, "CSRF-токен неверен");
        }
    }
    req.extensions_mut().insert(sess);
    next.run(req).await
}

// ── auth ─────────────────────────────────────────────────────────────────────

pub async fn login(State(st): State<AppState>, Json(b): Json<Value>) -> Response {
    let name = b["name"].as_str().unwrap_or("");
    let password = b["password"].as_str().unwrap_or("");
    match auth::login(&st.store, name, password).await {
        Some(sess) => {
            let mut res = ok(json!({
                "name": sess.name, "displayName": sess.display, "csrf": sess.csrf
            }));
            res.headers_mut().append(
                header::SET_COOKIE,
                auth::set_cookie_header(&sess.sid).parse().unwrap(),
            );
            st.store
                .log(json!({ "text": format!("Вход: {}", sess.name), "source": "auth" }))
                .await;
            res
        }
        None => err(StatusCode::UNAUTHORIZED, "неверное имя или пароль"),
    }
}

pub async fn logout(State(st): State<AppState>, Extension(sess): Extension<Session>) -> Response {
    auth::logout(&st.store, &sess.sid).await;
    let mut res = ok(json!({ "ok": true }));
    res.headers_mut().append(
        header::SET_COOKIE,
        auth::clear_cookie_header().parse().unwrap(),
    );
    res
}

pub async fn me(State(st): State<AppState>, Extension(sess): Extension<Session>) -> Response {
    let workspaces: Vec<Value> = st
        .store
        .list("workspaces", &[])
        .await
        .into_iter()
        .filter_map(|w| {
            auth::role_in(&w, &sess.name).map(|role| {
                json!({ "id": w["id"], "name": w["name"], "role": role })
            })
        })
        .collect();
    ok(json!({
        "name": sess.name, "displayName": sess.display, "csrf": sess.csrf,
        "workspaces": workspaces
    }))
}

pub async fn password(
    State(st): State<AppState>,
    Extension(sess): Extension<Session>,
    Json(b): Json<Value>,
) -> Response {
    let current = b["current"].as_str().unwrap_or("");
    let next = b["next"].as_str().unwrap_or("");
    match auth::change_password(&st.store, &sess.user_id, &sess.sid, current, next).await {
        Ok(()) => ok(json!({ "ok": true })),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

// ── обзор ────────────────────────────────────────────────────────────────────

pub async fn bootstrap(State(st): State<AppState>, Extension(sess): Extension<Session>) -> Response {
    let visible = visible_ws(&st, &sess).await;
    let workspaces: Vec<Value> = st
        .store
        .list("workspaces", &[])
        .await
        .into_iter()
        .filter(|w| visible.iter().any(|id| w["id"].as_str() == Some(id.as_str())))
        .collect();
    let stands: Vec<Value> = st.store.list("stands", &[]).await.into_iter().filter(|r| in_visible(r, &visible)).collect();
    let scenarios: Vec<Value> = st.store.list("scenarios", &[]).await.into_iter().filter(|r| in_visible(r, &visible)).collect();
    let mut runs: Vec<Value> = st.store.list("runs", &[]).await.into_iter().filter(|r| in_visible(r, &visible)).collect();
    sort_runs_desc(&mut runs);
    runs.truncate(40);
    let integrations: Vec<Value> = st.store.list("integrations", &[]).await.into_iter().filter(|r| in_visible(r, &visible)).collect();
    let mut logs = Vec::new();
    for row in st.store.logs(&[], 800).await {
        if log_visible(&st, &row, &visible).await { logs.push(row); }
        if logs.len() >= 120 { break; }
    }
    let mut safe_runs = Vec::new();
    for run in runs { safe_runs.push(public_run(&st, run).await); }
    let running: Vec<String> = safe_runs.iter().filter(|r| r["status"] == "running")
        .filter_map(|r| r["id"].as_str().map(String::from)).collect();
    ok(json!({
        "workspaces": workspaces, "stands": stands, "scenarios": scenarios,
        "runs": safe_runs, "integrations": integrations, "logs": logs,
        "hypervisor": driver::MODE, "running": running, "infraOperations": crate::osinstall::catalog()
    }))
}

// ── пространства ─────────────────────────────────────────────────────────────

pub async fn workspaces_list(State(st): State<AppState>, Extension(sess): Extension<Session>) -> Response {
    let visible = visible_ws(&st, &sess).await;
    let rows: Vec<Value> = st.store.list("workspaces", &[]).await.into_iter()
        .filter(|w| visible.iter().any(|id| w["id"].as_str() == Some(id.as_str())))
        .collect();
    ok(Value::Array(rows))
}

pub async fn workspaces_create(State(st): State<AppState>, Extension(sess): Extension<Session>, Json(b): Json<Value>) -> Response {
    if b["name"].as_str().unwrap_or("").is_empty() {
        return err(StatusCode::BAD_REQUEST, "нужно название");
    }
    if b.get("product").is_some() && !valid_label(&b["product"]) { return err(StatusCode::BAD_REQUEST, "неверный продукт"); }
    let kind = b["kind"].as_str().unwrap_or("lab");
    if !matches!(kind, "lab" | "acceptance") { return err(StatusCode::BAD_REQUEST, "kind: lab или acceptance"); }
    let ws = st.store.insert("workspaces", json!({
        "name": b["name"], "kind": kind, "shared": kind == "acceptance",
        "members": [{ "name": sess.name, "role": "owner" }],
        "release": b["release"].as_str().unwrap_or(""),
        "product": b["product"].as_str().unwrap_or("PAM")
    })).await;
    st.store.log(json!({ "text": format!("Создано пространство «{}»", ws["name"].as_str().unwrap_or("")), "workspaceId": ws["id"] })).await;
    created(ws)
}

pub async fn workspaces_patch(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>, Json(b): Json<Value>) -> Response {
    let role = role_in_ws(&st, &sess, &id).await;
    if !auth::can_edit(role.as_deref()) { return forbidden(); }
    if !patch_fields(&b, &["name", "kind", "release", "shared", "members"]) {
        return err(StatusCode::BAD_REQUEST, "недопустимые поля пространства");
    }
    if let Some(members) = b.get("members") {
        if role.as_deref() != Some("owner") { return forbidden(); }
        let Some(members) = members.as_array() else { return err(StatusCode::BAD_REQUEST, "members должен быть массивом"); };
        let mut names = std::collections::HashSet::new();
        let valid = members.iter().all(|m| {
            m["name"].as_str().is_some_and(|n| !n.trim().is_empty() && names.insert(n))
                && matches!(m["role"].as_str(), Some("owner" | "editor" | "viewer"))
        });
        if !valid || !members.iter().any(|m| m["role"] == "owner") {
            return err(StatusCode::BAD_REQUEST, "нужен владелец, уникальные участники и допустимые роли");
        }
    }
    match st.store.update("workspaces", &id, b).await {
        Some(ws) => ok(ws),
        None => not_found(),
    }
}

// ── стенды ───────────────────────────────────────────────────────────────────

pub async fn stands_list(State(st): State<AppState>, Extension(sess): Extension<Session>, Query(q): Query<HashMap<String, String>>) -> Response {
    let visible = visible_ws(&st, &sess).await;
    let mut rows: Vec<Value> = st.store.list("stands", &[]).await.into_iter()
        .filter(|r| in_visible(r, &visible))
        .collect();
    if let Some(ws_id) = qs(&q, "workspaceId") {
        rows.retain(|r| r["workspaceId"].as_str() == Some(ws_id));
    }
    ok(Value::Array(rows))
}

pub async fn stands_get(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    let Some(s) = st.store.get("stands", &id).await else { return err(StatusCode::NOT_FOUND, "стенд не найден"); };
    if role_in_ws(&st, &sess, s["workspaceId"].as_str().unwrap_or("")).await.is_none() {
        return not_found();
    }
    let mut runs: Vec<Value> = st.store.list("runs", &[("standId", &id)]).await;
    sort_runs_desc(&mut runs);
    let mut out = s;
    let mut safe_runs = Vec::new();
    for run in runs {
        if run["workspaceId"] == out["workspaceId"] { safe_runs.push(public_run(&st, run).await); }
    }
    out["runs"] = Value::Array(safe_runs);
    ok(out)
}

pub async fn stands_create(State(st): State<AppState>, Extension(sess): Extension<Session>, Json(b): Json<Value>) -> Response {
    let name = b["name"].as_str().unwrap_or("");
    let ws_id = b["workspaceId"].as_str().unwrap_or("");
    if name.is_empty() || ws_id.is_empty() {
        return err(StatusCode::BAD_REQUEST, "нужны название и пространство");
    }
    if !auth::can_edit(role_in_ws(&st, &sess, ws_id).await.as_deref()) {
        return forbidden();
    }
    let product = b["product"].as_str().unwrap_or("PAM");
    if !valid_label(&json!(product)) { return err(StatusCode::BAD_REQUEST, "неверный продукт"); }
    let count = (b["vmCount"].as_i64().unwrap_or(1)).clamp(1, 6) as usize;
    let version = b["version"].as_str().unwrap_or("24.4.0");
    let mut vms = Vec::new();
    if let Some(custom) = b.get("vms") {
        let Some(custom) = custom.as_array().filter(|x| !x.is_empty() && x.len() <= 32) else {
            return err(StatusCode::BAD_REQUEST, "укажите от 1 до 32 узлов");
        };
        let mut names = std::collections::HashSet::new();
        for (i, spec) in custom.iter().enumerate() {
            if !valid_label(&spec["name"]) || !valid_label(&spec["role"]) || !names.insert(spec["name"].as_str().unwrap()) {
                return err(StatusCode::BAD_REQUEST, "имена и роли узлов обязательны, имена уникальны в группе");
            }
            vms.push(new_workspace_vm(spec, product, version, i));
        }
    } else {
        for i in 0..count {
            let role = if count > 1 && i == 0 { "mgmt" } else { "collector" };
            let vm_name = if role == "mgmt" { format!("{name}-mgmt") } else { format!("{name}-c{i}") };
            vms.push(new_workspace_vm(&json!({"name": vm_name, "role": role}), product, version, i));
        }
    }
    let leader = vms.iter().find(|v| matches!(v["role"].as_str(), Some("mgmt" | "master")));
    let links: Vec<Value> = leader.map_or_else(Vec::new, |lead| vms.iter()
        .filter(|v| v["id"] != lead["id"] && matches!(v["role"].as_str(), Some("collector" | "worker")))
        .map(|v| json!({"from": v["id"], "to": lead["id"], "label": "управление"})).collect());
    let count = vms.len();
    let stand = st.store.insert("stands", json!({
        "workspaceId": ws_id, "name": name, "product": product,
        "version": version,
        "status": "created", "host": b["host"].as_str().unwrap_or("pve-01.lab.local"),
        "iso": b["iso"].as_str().unwrap_or("pam-24.4.0-x86_64.iso"),
        "vms": vms, "links": links, "note": b["note"].as_str().unwrap_or("")
    })).await;
    st.store.log(json!({ "text": format!("Создан стенд «{}» ({} ВМ)", stand["name"].as_str().unwrap_or(""), count), "workspaceId": ws_id, "standId": stand["id"] })).await;
    created(stand)
}

fn new_workspace_vm(spec: &Value, product: &str, version: &str, index: usize) -> Value {
    let name = spec["name"].as_str().unwrap_or("node");
    let role = spec["role"].as_str().unwrap_or("worker");
    let ip = spec["ip"].as_str().filter(|x| !x.trim().is_empty()).map(String::from)
        .unwrap_or_else(|| format!("10.40.{}.{}", rand::random::<u8>() % 200, 20 + index % 200));
    let vm_product = if product == "PAM" && role == "mgmt" { "PAM Server" } else if product == "PAM" && role == "collector" { "PAM Collector" } else { product };
    json!({
        "id": crate::util::uid("vm"), "name": name, "role": role, "ip": ip,
        "os": spec["os"].as_str().unwrap_or("Debian 12"), "status": "created",
        "cpu": 4, "ram": 8192, "disk": 60, "product": vm_product,
        "version": spec["version"].as_str().unwrap_or(version),
        "config": { "hostname": name, "domainController": "", "domain": "", "region": "msk", "managementServer": "", "tls": false, "configured": false }
    })
}

pub async fn vm_create(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>, Json(b): Json<Value>) -> Response {
    let Some(stand) = st.store.get("stands", &id).await else { return not_found(); };
    let ws_id = stand["workspaceId"].as_str().unwrap_or("");
    if !auth::can_edit(role_in_ws(&st, &sess, ws_id).await.as_deref()) { return forbidden(); }
    if !valid_label(&b["name"]) || !valid_label(&b["role"]) { return err(StatusCode::BAD_REQUEST, "нужны имя и роль узла"); }
    let vm = new_workspace_vm(&b, stand["product"].as_str().unwrap_or("PAM"), stand["version"].as_str().unwrap_or(""), 0);
    let mut inserted = false;
    let updated = st.store.update_with("stands", &id, |current| {
        if current["status"] == "running" { return; }
        if let Some(nodes) = current["vms"].as_array_mut() {
            if nodes.len() < 32 && !nodes.iter().any(|v| v["name"] == vm["name"]) {
                nodes.push(vm.clone());
                inserted = true;
            }
        }
        if !inserted { return; }
        let nodes = current["vms"].as_array().cloned().unwrap_or_default();
        if let Some(lead) = nodes.iter().find(|n| matches!(n["role"].as_str(), Some("master" | "mgmt"))) {
            if let Some(links) = current["links"].as_array_mut() {
                for n in nodes.iter().filter(|n| matches!(n["role"].as_str(), Some("worker" | "collector"))) {
                    if !links.iter().any(|link| link["from"] == n["id"] && link["to"] == lead["id"]) {
                        links.push(json!({"from": n["id"], "to": lead["id"], "label": "управление"}));
                    }
                }
            }
        }
    }).await;
    if updated.is_none() { return not_found(); }
    if !inserted { return err(StatusCode::CONFLICT, "группа занята, заполнена или имя уже существует"); }
    st.store.log(json!({"text": format!("Добавлен узел {}", vm["name"].as_str().unwrap_or("")), "workspaceId": ws_id, "standId": id, "source": "stand"})).await;
    created(vm)
}

pub async fn stands_delete(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    let Some(stand) = st.store.get("stands", &id).await else { return not_found(); };
    if !auth::can_edit(role_in_ws(&st, &sess, stand["workspaceId"].as_str().unwrap_or("")).await.as_deref()) { return forbidden(); }
    if stand["status"] == "running" { return err(StatusCode::CONFLICT, "стенд используется выполняемым сценарием"); }
    let removed = st.store.remove("stands", &id).await;
    if removed {
        st.store.log(json!({ "text": "Стенд удалён", "workspaceId": stand["workspaceId"], "standId": id, "level": "warn" })).await;
    }
    j(if removed { StatusCode::OK } else { StatusCode::NOT_FOUND }, json!({ "ok": removed }))
}

pub async fn vm_power(State(st): State<AppState>, Extension(sess): Extension<Session>, Path((id, vm_id)): Path<(String, String)>, Json(b): Json<Value>) -> Response {
    let Some(stand) = st.store.get("stands", &id).await else { return err(StatusCode::NOT_FOUND, "стенд не найден"); };
    if !auth::can_edit(role_in_ws(&st, &sess, stand["workspaceId"].as_str().unwrap_or("")).await.as_deref()) {
        return forbidden();
    }
    let stop = match b["action"].as_str() {
        Some("stop") => true,
        Some("start") => false,
        _ => return err(StatusCode::BAD_REQUEST, "action: start или stop"),
    };
    let mut found = None;
    st.store.update_with("stands", &id, |s| {
        if let Some(vms) = s["vms"].as_array_mut() {
            for v in vms.iter_mut() {
                if v["id"].as_str() == Some(vm_id.as_str()) {
                    v["status"] = json!(if stop { "stopped" } else { "running" });
                    found = Some(v.clone());
                }
            }
        }
    }).await;
    match found {
        Some(vm) => {
            st.store.log(json!({ "text": format!("ВМ {}: {}", vm["name"].as_str().unwrap_or(""), if stop { "остановлена" } else { "запущена" }), "standId": id, "source": "stand" })).await;
            ok(vm)
        }
        None => err(StatusCode::NOT_FOUND, "ВМ не найдена"),
    }
}

// ── сценарии ─────────────────────────────────────────────────────────────────

pub async fn scenarios_list(State(st): State<AppState>, Extension(sess): Extension<Session>, Query(q): Query<HashMap<String, String>>) -> Response {
    let visible = visible_ws(&st, &sess).await;
    let mut rows: Vec<Value> = st.store.list("scenarios", &[]).await.into_iter().filter(|r| in_visible(r, &visible)).collect();
    if let Some(ws_id) = qs(&q, "workspaceId") {
        rows.retain(|r| r["workspaceId"].as_str() == Some(ws_id));
    }
    ok(Value::Array(rows))
}

pub async fn scenarios_get(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    match st.store.get("scenarios", &id).await {
        Some(s) if role_in_ws(&st, &sess, s["workspaceId"].as_str().unwrap_or("")).await.is_some() => ok(s),
        _ => err(StatusCode::NOT_FOUND, "сценарий не найден"),
    }
}

pub async fn scenarios_create(State(st): State<AppState>, Extension(sess): Extension<Session>, Json(b): Json<Value>) -> Response {
    let name = b["name"].as_str().unwrap_or("");
    let ws_id = b["workspaceId"].as_str().unwrap_or("");
    if name.is_empty() || ws_id.is_empty() {
        return err(StatusCode::BAD_REQUEST, "нужны название и пространство");
    }
    if !auth::can_edit(role_in_ws(&st, &sess, ws_id).await.as_deref()) {
        return forbidden();
    }
    let stages = b.get("stages").cloned().unwrap_or_else(|| {
        json!([{ "id": "st_conf", "type": "config", "name": "Первоначальная настройка", "steps": b["steps"].as_array().cloned().unwrap_or_default() }])
    });
    let mut sc = json!({
        "workspaceId": ws_id, "name": name, "product": b["product"].as_str().unwrap_or("PAM"),
        "version": b["version"].as_str().unwrap_or("24.4.0"),
        "description": b["description"].as_str().unwrap_or("Записано рекордером"),
        "params": b.get("params").cloned().unwrap_or_else(seed::default_params),
        "stages": stages
    });
    if let Some(roles) = b.get("allowedRoles") { sc["allowedRoles"] = roles.clone(); }
    if let Err(e) = validate_scenario(&sc) { return err(StatusCode::BAD_REQUEST, &e); }
    clear_secret_examples(&mut sc);
    let sc = st.store.insert("scenarios", sc).await;
    st.store.log(json!({ "text": format!("Сохранён сценарий «{}»", sc["name"].as_str().unwrap_or("")), "workspaceId": ws_id })).await;
    created(sc)
}

pub async fn scenarios_patch(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>, Json(mut b): Json<Value>) -> Response {
    let Some(mut sc) = st.store.get("scenarios", &id).await else { return not_found(); };
    if !auth::can_edit(role_in_ws(&st, &sess, sc["workspaceId"].as_str().unwrap_or("")).await.as_deref()) { return forbidden(); }
    if !patch_fields(&b, &["name", "version", "description", "params", "stages", "allowedRoles", "product"]) {
        return err(StatusCode::BAD_REQUEST, "недопустимые поля сценария");
    }
    for (k, v) in b.as_object().unwrap() { sc[k] = v.clone(); }
    if let Err(e) = validate_scenario(&sc) { return err(StatusCode::BAD_REQUEST, &e); }
    clear_secret_examples(&mut b);
    match st.store.update("scenarios", &id, b).await {
        Some(sc) => {
            st.store.log(json!({ "text": format!("Сценарий «{}» обновлён", sc["name"].as_str().unwrap_or("")), "workspaceId": sc["workspaceId"] })).await;
            ok(sc)
        }
        None => not_found(),
    }
}

pub async fn scenarios_delete(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    if let Some(s) = st.store.get("scenarios", &id).await {
        if !auth::can_edit(role_in_ws(&st, &sess, s["workspaceId"].as_str().unwrap_or("")).await.as_deref()) {
            return forbidden();
        }
    }
    ok(json!({ "ok": st.store.remove("scenarios", &id).await }))
}

// ── выполнения ───────────────────────────────────────────────────────────────

pub async fn runs_list(State(st): State<AppState>, Extension(sess): Extension<Session>, Query(q): Query<HashMap<String, String>>) -> Response {
    let visible = visible_ws(&st, &sess).await;
    let mut rows: Vec<Value> = st.store.list("runs", &[]).await.into_iter().filter(|r| in_visible(r, &visible)).collect();
    if let Some(ws_id) = qs(&q, "workspaceId") {
        rows.retain(|r| r["workspaceId"].as_str() == Some(ws_id));
    }
    if let Some(stand_id) = qs(&q, "standId") {
        rows.retain(|r| r["standId"].as_str() == Some(stand_id));
    }
    sort_runs_desc(&mut rows);
    let mut safe = Vec::new();
    for run in rows { safe.push(public_run(&st, run).await); }
    ok(Value::Array(safe))
}

pub async fn runs_get(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    match st.store.get("runs", &id).await {
        Some(r) if role_in_ws(&st, &sess, r["workspaceId"].as_str().unwrap_or("")).await.is_some() => ok(public_run(&st, r).await),
        _ => err(StatusCode::NOT_FOUND, "выполнение не найдено"),
    }
}

pub async fn runs_create(State(st): State<AppState>, Extension(sess): Extension<Session>, Json(mut b): Json<Value>) -> Response {
    let Some(stand_id) = b["standId"].as_str() else { return err(StatusCode::BAD_REQUEST, "нужен standId"); };
    let Some(stand) = st.store.get("stands", stand_id).await else { return err(StatusCode::BAD_REQUEST, "стенд не найден"); };
    let ws_id = stand["workspaceId"].as_str().unwrap_or("");
    if !auth::can_edit(role_in_ws(&st, &sess, ws_id).await.as_deref()) { return forbidden(); }
    let Some(sc_id) = b["scenarioId"].as_str() else { return err(StatusCode::BAD_REQUEST, "нужен scenarioId"); };
    let Some(sc) = st.store.get("scenarios", sc_id).await else { return not_found(); };
    if role_in_ws(&st, &sess, sc["workspaceId"].as_str().unwrap_or("")).await.is_none() { return not_found(); }
    if b.get("workspaceId").is_some() && b["workspaceId"].as_str() != Some(ws_id) { return forbidden(); }
    b["workspaceId"] = json!(ws_id);
    b["trigger"] = json!(sess.name);
    match st.run.start(b).await {
        Ok(run) => created(public_run(&st, run).await),
        Err(e) => err(StatusCode::BAD_REQUEST, &e),
    }
}

pub async fn runs_cancel(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    if let Some(r) = st.store.get("runs", &id).await {
        if !auth::can_edit(role_in_ws(&st, &sess, r["workspaceId"].as_str().unwrap_or("")).await.as_deref()) {
            return forbidden();
        }
    }
    ok(json!({ "ok": st.run.cancel(&id).await }))
}

// Конвейеры — сохранённые последовательности выполнения, ограниченные пространством.
pub async fn pipelines_list(State(st): State<AppState>, Extension(sess): Extension<Session>) -> Response {
    let visible = visible_ws(&st, &sess).await;
    ok(Value::Array(st.store.list("pipelines", &[]).await.into_iter().filter(|r| in_visible(r, &visible)).collect()))
}

async fn validate_pipeline(st: &AppState, ws: &str, b: &Value) -> Result<(), String> {
    if !valid_label(&b["name"]) { return Err("нужно название конвейера".into()); }
    let steps = b["steps"].as_array().filter(|s| !s.is_empty() && s.len() <= 32).ok_or("нужно от 1 до 32 этапов")?;
    for step in steps {
        if !valid_label(&step["role"]) { return Err("укажите роль или *".into()); }
        let id = step["scenarioId"].as_str().ok_or("нужен идентификатор сценария")?;
        let sc = st.store.get("scenarios", id).await.ok_or("сценарий не найден")?;
        if sc["workspaceId"].as_str() != Some(ws) { return Err("сценарий должен принадлежать пространству конвейера".into()); }
    }
    Ok(())
}

pub async fn pipelines_create(State(st): State<AppState>, Extension(sess): Extension<Session>, Json(b): Json<Value>) -> Response {
    let ws = b["workspaceId"].as_str().unwrap_or("");
    if !auth::can_edit(role_in_ws(&st, &sess, ws).await.as_deref()) { return forbidden(); }
    if let Err(e) = validate_pipeline(&st, ws, &b).await { return err(StatusCode::BAD_REQUEST, &e); }
    created(st.store.insert("pipelines", json!({"workspaceId": ws, "name": b["name"], "steps": b["steps"]})).await)
}

pub async fn pipelines_patch(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>, Json(b): Json<Value>) -> Response {
    let Some(mut old) = st.store.get("pipelines", &id).await else { return not_found(); };
    let ws = old["workspaceId"].as_str().unwrap_or("").to_string();
    if !auth::can_edit(role_in_ws(&st, &sess, &ws).await.as_deref()) { return forbidden(); }
    if !patch_fields(&b, &["name", "steps"]) { return err(StatusCode::BAD_REQUEST, "недопустимые поля"); }
    for (k,v) in b.as_object().unwrap() { old[k] = v.clone(); }
    if let Err(e) = validate_pipeline(&st, &ws, &old).await { return err(StatusCode::BAD_REQUEST, &e); }
    match st.store.update("pipelines", &id, b).await { Some(p) => ok(p), None => not_found() }
}

pub async fn pipelines_delete(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    let Some(old) = st.store.get("pipelines", &id).await else { return not_found(); };
    if !auth::can_edit(role_in_ws(&st, &sess, old["workspaceId"].as_str().unwrap_or("")).await.as_deref()) { return forbidden(); }
    ok(json!({"ok": st.store.remove("pipelines", &id).await}))
}

// ── журнал и интеграции ──────────────────────────────────────────────────────

pub async fn logs_list(State(st): State<AppState>, Extension(sess): Extension<Session>, Query(q): Query<HashMap<String, String>>) -> Response {
    let visible = visible_ws(&st, &sess).await;
    let mut filter: Vec<(&str, &str)> = Vec::new();
    for k in ["workspaceId", "standId", "runId", "source", "level"] {
        if let Some(v) = qs(&q, k) {
            filter.push((k, v));
        }
    }
    let limit = qs(&q, "limit").and_then(|s| s.parse().ok()).unwrap_or(200);
    let mut rows = Vec::new();
    for row in st.store.logs(&filter, 800).await {
        if rows.len() >= limit { break; }
        if log_visible(&st, &row, &visible).await { rows.push(row); }
    }
    ok(Value::Array(rows))
}

pub async fn integrations_list(State(st): State<AppState>, Extension(sess): Extension<Session>, Query(q): Query<HashMap<String, String>>) -> Response {
    let visible = visible_ws(&st, &sess).await;
    let mut rows: Vec<Value> = st.store.list("integrations", &[]).await.into_iter().filter(|r| in_visible(r, &visible)).collect();
    if let Some(ws_id) = qs(&q, "workspaceId") {
        rows.retain(|r| r["workspaceId"].as_str() == Some(ws_id));
    }
    ok(Value::Array(rows))
}

pub async fn integrations_patch(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>, Json(b): Json<Value>) -> Response {
    if let Some(it) = st.store.get("integrations", &id).await {
        if !auth::can_edit(role_in_ws(&st, &sess, it["workspaceId"].as_str().unwrap_or("")).await.as_deref()) {
            return forbidden();
        }
    }
    if !patch_fields(&b, &["url", "node", "name", "note"]) {
        return err(StatusCode::BAD_REQUEST, "недопустимые поля интеграции");
    }
    match st.store.update("integrations", &id, b).await {
        Some(it) => ok(it),
        None => not_found(),
    }
}

pub async fn integrations_test(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    let Some(it) = st.store.get("integrations", &id).await else { return not_found(); };
    if !auth::can_edit(role_in_ws(&st, &sess, it["workspaceId"].as_str().unwrap_or("")).await.as_deref()) {
        return forbidden();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ok_flag = !it["url"].as_str().unwrap_or("").is_empty();
    let next = st.store.update("integrations", &id, json!({
        "status": if ok_flag { "connected" } else { "error" },
        "mode": "simulation",
        "checkedAt": crate::util::now_iso()
    })).await;
    st.store.log(json!({
        "level": if ok_flag { "info" } else { "warn" },
        "text": format!("Проверка «{}»: {}", it["name"].as_str().unwrap_or(""), if ok_flag { "соединение установлено (симуляция)" } else { "адрес не задан" }),
        "workspaceId": it["workspaceId"]
    })).await;
    ok(json!({ "ok": ok_flag, "integration": next }))
}

// ── конфигурация ВМ ──────────────────────────────────────────────────────────

pub async fn vm_config_get(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(vm_id): Path<String>) -> Response {
    match find_vm(&st, &vm_id).await {
        Some((stand, vm)) if role_in_ws(&st, &sess, stand["workspaceId"].as_str().unwrap_or("")).await.is_some() => ok(vm["config"].clone()),
        _ => err(StatusCode::NOT_FOUND, "ВМ не найдена"),
    }
}

/// Демо-браузер получает краткоживущий маркер конкретной ВМ. При обычном
/// входе запись возможна только с ролью editor/owner и CSRF-токеном.
async fn vm_write_access(st: &AppState, headers: &HeaderMap, stand: &Value, vm_id: &str, token: Option<&str>, require_csrf: bool) -> Option<String> {
    if token.is_some_and(|t| st.store.valid_demo_token(vm_id, t)) { return Some(String::new()); }
    let sid = auth::sid_from_cookie(headers.get(header::COOKIE).and_then(|v| v.to_str().ok()))?;
    let sess = auth::session_user(&st.store, &sid).await?;
    if !auth::can_edit(role_in_ws(st, &sess, stand["workspaceId"].as_str().unwrap_or("")).await.as_deref()) { return None; }
    if require_csrf && headers.get("x-csrf-token").and_then(|v| v.to_str().ok()) != Some(sess.csrf.as_str()) { return None; }
    Some(sess.csrf)
}

pub async fn vm_config_post(State(st): State<AppState>, Path(vm_id): Path<String>, Query(q): Query<HashMap<String, String>>, headers: HeaderMap, Json(b): Json<Value>) -> Response {
    let Some((stand, vm)) = find_vm(&st, &vm_id).await else { return not_found(); };
    if vm_write_access(&st, &headers, &stand, &vm_id, qs(&q, "demo_token"), true).await.is_none() { return forbidden(); }
    let allowed = ["hostname", "domainController", "domain", "region", "managementServer", "tls"];
    if !patch_fields(&b, &allowed) || !b.as_object().unwrap().iter().all(|(k, v)| {
        if k == "tls" { v.is_boolean() } else { v.is_string() }
    }) { return err(StatusCode::BAD_REQUEST, "некорректная конфигурация ВМ"); }
    let stand_id = stand["id"].as_str().unwrap_or("").to_string();
    let vm_name = vm["name"].as_str().unwrap_or("").to_string();
    let mut config = Value::Null;
    st.store.update_with("stands", &stand_id, |s| {
        if let Some(vms) = s["vms"].as_array_mut() {
            for v in vms.iter_mut() {
                if v["id"].as_str() == Some(vm_id.as_str()) {
                    for (k, val) in b.as_object().unwrap() { v["config"][k] = val.clone(); }
                    v["config"]["configured"] = json!(true);
                    v["status"] = json!("running");
                    config = v["config"].clone();
                }
            }
        }
    }).await;
    if config.is_null() { return not_found(); }
    st.store.log(json!({ "source": "stand", "workspaceId": stand["workspaceId"], "standId": stand_id,
        "text": format!("ВМ {vm_name}: настройки сохранены ({})", config["hostname"].as_str().unwrap_or("")) })).await;
    ok(config)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;").replace('\'', "&#39;")
}

fn script_json(v: &Value) -> String {
    // JSON экранируется также для HTML script-контекста (</script>, U+2028/2029).
    v.to_string().replace('<', "\\u003c").replace('>', "\\u003e").replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

/// Подстановка из исходного шаблона за один проход: ввод пользователя не
/// интерпретируется как следующий плейсхолдер.
fn render_template(tpl: &str, values: &[(&str, String)]) -> String {
    let mut remaining = tpl;
    let mut out = String::new();
    while let Some(start) = remaining.find("{{") {
        out.push_str(&remaining[..start]);
        remaining = &remaining[start..];
        if let Some(end) = remaining.find("}}") {
            let key = &remaining[2..end];
            if let Some((_, value)) = values.iter().find(|(k, _)| *k == key) { out.push_str(value); }
            else { out.push_str(&remaining[..end + 2]); }
            remaining = &remaining[end + 2..];
        } else { break; }
    }
    out.push_str(remaining);
    out
}

pub async fn product_page(State(st): State<AppState>, Path(vm_id): Path<String>, Query(q): Query<HashMap<String, String>>, headers: HeaderMap) -> Response {
    let Some((stand, vm)) = find_vm(&st, &vm_id).await else { return not_found(); };
    let token = qs(&q, "demo_token").filter(|t| st.store.valid_demo_token(&vm_id, t));
    let Some(csrf) = vm_write_access(&st, &headers, &stand, &vm_id, token, false).await else { return forbidden(); };
    let tpl = crate::WEB.get_file("product.html").and_then(|f| f.contents_utf8()).unwrap_or("");
    let html = render_template(tpl, &[
        ("VM_ID", script_json(&vm["id"])),
        ("VM_NAME", html_escape(vm["name"].as_str().unwrap_or(""))),
        ("VM_IP", html_escape(vm["ip"].as_str().unwrap_or(""))),
        ("PRODUCT", html_escape(vm["product"].as_str().unwrap_or(""))),
        ("VERSION", html_escape(vm["version"].as_str().unwrap_or(""))),
        ("CONFIG", script_json(&vm["config"])),
        ("DEMO_TOKEN", script_json(&json!(token.unwrap_or("")))),
        ("CSRF", script_json(&json!(csrf))),
    ]);
    (StatusCode::OK, [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
    ], html).into_response()
}

pub async fn healthz() -> Response {
    ok(json!({ "ok": true }))
}

/// Переключение UI (новый/классический) без перезапуска — cookie на браузер.
pub async fn ui_switch(Json(b): Json<Value>) -> Response {
    let mode = match b["mode"].as_str() { Some("classic") => "classic", Some("new") => "new", Some("workspace") => "workspace", _ => return err(StatusCode::BAD_REQUEST, "неизвестный интерфейс") };
    let mut res = ok(json!({ "ok": true, "mode": mode }));
    res.headers_mut().append(
        header::SET_COOKIE,
        format!("rl_ui={mode}; Path=/; Max-Age=31536000; SameSite=Lax")
            .parse()
            .unwrap(),
    );
    res
}