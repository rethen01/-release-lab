//! REST API платформы — порт api.js прототипа + авторизация (фаза 3).
//! Маршруты и формы ответов совпадают с прототипом, чтобы UI работал без переделок.

use std::collections::HashMap;
use std::time::Duration;

use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{header, Method, StatusCode};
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

async fn visible_ws(st: &AppState, sess: &Session) -> Vec<String> {
    st.store
        .list("workspaces", &[])
        .await
        .into_iter()
        .filter(|w| auth::role_in(w, &sess.name).is_some())
        .map(|w| w["id"].as_str().unwrap_or("").to_string())
        .collect()
}

async fn role_in_ws(st: &AppState, sess: &Session, ws_id: &str) -> Option<String> {
    let w = st.store.get("workspaces", ws_id).await?;
    auth::role_in(&w, &sess.name)
}

fn in_visible(row: &Value, visible: &[String]) -> bool {
    match row["workspaceId"].as_str() {
        Some(id) => visible.iter().any(|v| v == id),
        None => true,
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
    // Страница продукта на ВМ пишет свой конфиг без сессии (браузер стенда).
    let exempt = path == "/api/auth/login"
        || (method == Method::POST && path.starts_with("/api/vm/") && path.ends_with("/config"));
    if exempt {
        return next.run(req).await;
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
    match auth::change_password(&st.store, &sess.user_id, current, next).await {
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
    let logs: Vec<Value> = st.store.logs(&[], 120).await.into_iter().filter(|r| in_visible(r, &visible)).collect();
    ok(json!({
        "workspaces": workspaces, "stands": stands, "scenarios": scenarios,
        "runs": runs, "integrations": integrations, "logs": logs,
        "hypervisor": driver::MODE, "running": st.run.running().await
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
    let kind = b["kind"].as_str().unwrap_or("lab");
    let ws = st.store.insert("workspaces", json!({
        "name": b["name"], "kind": kind, "shared": kind == "acceptance",
        "members": [{ "name": sess.name, "role": "owner" }],
        "release": b["release"].as_str().unwrap_or("")
    })).await;
    st.store.log(json!({ "text": format!("Создано пространство «{}»", ws["name"].as_str().unwrap_or("")), "workspaceId": ws["id"] })).await;
    created(ws)
}

pub async fn workspaces_patch(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>, Json(b): Json<Value>) -> Response {
    if !auth::can_edit(role_in_ws(&st, &sess, &id).await.as_deref()) {
        return forbidden();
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
    out["runs"] = Value::Array(runs);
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
    let count = (b["vmCount"].as_i64().unwrap_or(1)).clamp(1, 6) as usize;
    let mut vms = Vec::new();
    for i in 0..count {
        let role = if count > 1 && i == 0 { "mgmt" } else { "collector" };
        let vm_name = if role == "mgmt" { format!("{name}-mgmt") } else { format!("{name}-c{i}") };
        let ip = format!("10.40.{}.{}", rand::random::<u8>() % 200, 20 + i);
        vms.push(json!({
            "id": crate::util::uid("vm"), "name": vm_name, "role": role, "ip": ip,
            "os": "Debian 12", "status": "created", "cpu": 4, "ram": 8192, "disk": 60,
            "product": if role == "mgmt" { "PAM Server" } else { "PAM Collector" },
            "version": b["version"].as_str().unwrap_or("24.4.0"),
            "config": { "hostname": vm_name, "domainController": "", "domain": "", "region": "msk", "managementServer": "", "tls": false, "configured": false }
        }));
    }
    let links: Vec<Value> = if count > 1 {
        vms[1..].iter().map(|v| json!({ "from": v["id"], "to": vms[0]["id"], "label": "управление" })).collect()
    } else {
        vec![]
    };
    let stand = st.store.insert("stands", json!({
        "workspaceId": ws_id, "name": name, "product": "PAM",
        "version": b["version"].as_str().unwrap_or("24.4.0"),
        "status": "created", "host": b["host"].as_str().unwrap_or("pve-01.lab.local"),
        "iso": b["iso"].as_str().unwrap_or("pam-24.4.0-x86_64.iso"),
        "vms": vms, "links": links, "note": b["note"].as_str().unwrap_or("")
    })).await;
    st.store.log(json!({ "text": format!("Создан стенд «{}» ({} ВМ)", stand["name"].as_str().unwrap_or(""), count), "workspaceId": ws_id, "standId": stand["id"] })).await;
    created(stand)
}

pub async fn stands_delete(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    if let Some(s) = st.store.get("stands", &id).await {
        if !auth::can_edit(role_in_ws(&st, &sess, s["workspaceId"].as_str().unwrap_or("")).await.as_deref()) {
            return forbidden();
        }
    }
    let removed = st.store.remove("stands", &id).await;
    st.store.log(json!({ "text": "Стенд удалён", "standId": id, "level": "warn" })).await;
    j(if removed { StatusCode::OK } else { StatusCode::NOT_FOUND }, json!({ "ok": removed }))
}

pub async fn vm_power(State(st): State<AppState>, Extension(sess): Extension<Session>, Path((id, vm_id)): Path<(String, String)>, Json(b): Json<Value>) -> Response {
    let Some(stand) = st.store.get("stands", &id).await else { return err(StatusCode::NOT_FOUND, "стенд не найден"); };
    if !auth::can_edit(role_in_ws(&st, &sess, stand["workspaceId"].as_str().unwrap_or("")).await.as_deref()) {
        return forbidden();
    }
    let stop = b["action"].as_str() == Some("stop");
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
    let sc = st.store.insert("scenarios", json!({
        "workspaceId": ws_id, "name": name, "product": "PAM",
        "version": b["version"].as_str().unwrap_or("24.4.0"),
        "description": b["description"].as_str().unwrap_or("Записано рекордером"),
        "params": b.get("params").cloned().unwrap_or_else(seed::default_params),
        "stages": stages
    })).await;
    st.store.log(json!({ "text": format!("Сохранён сценарий «{}»", sc["name"].as_str().unwrap_or("")), "workspaceId": ws_id })).await;
    created(sc)
}

pub async fn scenarios_patch(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>, Json(b): Json<Value>) -> Response {
    if let Some(s) = st.store.get("scenarios", &id).await {
        if !auth::can_edit(role_in_ws(&st, &sess, s["workspaceId"].as_str().unwrap_or("")).await.as_deref()) {
            return forbidden();
        }
    }
    match st.store.update("scenarios", &id, b).await {
        Some(sc) => {
            st.store.log(json!({ "text": format!("Сценарий «{}» обновлён", sc["name"].as_str().unwrap_or("")) })).await;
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
    ok(Value::Array(rows))
}

pub async fn runs_get(State(st): State<AppState>, Extension(sess): Extension<Session>, Path(id): Path<String>) -> Response {
    match st.store.get("runs", &id).await {
        Some(r) if role_in_ws(&st, &sess, r["workspaceId"].as_str().unwrap_or("")).await.is_some() => ok(r),
        _ => err(StatusCode::NOT_FOUND, "выполнение не найдено"),
    }
}

pub async fn runs_create(State(st): State<AppState>, Extension(sess): Extension<Session>, Json(mut b): Json<Value>) -> Response {
    if let Some(stand_id) = b["standId"].as_str() {
        if let Some(stand) = st.store.get("stands", stand_id).await {
            let ws_id = stand["workspaceId"].as_str().unwrap_or("");
            if !auth::can_edit(role_in_ws(&st, &sess, ws_id).await.as_deref()) {
                return forbidden();
            }
            if b.get("workspaceId").is_none() {
                b["workspaceId"] = json!(ws_id);
            }
        }
    }
    b["trigger"] = json!(sess.name);
    match st.run.start(b).await {
        Ok(run) => created(run),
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
    let rows: Vec<Value> = st.store.logs(&filter, limit).await.into_iter().filter(|r| in_visible(r, &visible)).collect();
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

pub async fn vm_config_get(State(st): State<AppState>, Path(vm_id): Path<String>) -> Response {
    match find_vm(&st, &vm_id).await {
        Some((_, vm)) => ok(vm["config"].clone()),
        None => err(StatusCode::NOT_FOUND, "ВМ не найдена"),
    }
}

/// Пишет страница продукта из браузера стенда (без сессии, exempt в middleware).
pub async fn vm_config_post(State(st): State<AppState>, Path(vm_id): Path<String>, Json(b): Json<Value>) -> Response {
    let Some((stand, mut vm)) = find_vm(&st, &vm_id).await else {
        return err(StatusCode::NOT_FOUND, "ВМ не найдена");
    };
    if let Some(obj) = b.as_object() {
        for (k, v) in obj {
            vm["config"][k] = v.clone();
        }
    }
    vm["config"]["configured"] = json!(true);
    vm["status"] = json!("running");
    let stand_id = stand["id"].as_str().unwrap_or("").to_string();
    let config = vm["config"].clone();
    let vm_name = vm["name"].as_str().unwrap_or("").to_string();
    st.store.update_with("stands", &stand_id, |s| {
        if let Some(vms) = s["vms"].as_array_mut() {
            for v in vms.iter_mut() {
                if v["id"].as_str() == Some(vm_id.as_str()) {
                    *v = vm.clone();
                }
            }
        }
    }).await;
    st.store.log(json!({ "source": "stand", "standId": stand_id,
        "text": format!("ВМ {vm_name}: настройки сохранены ({})", config["hostname"].as_str().unwrap_or("")) })).await;
    ok(config)
}

// ── страница продукта на ВМ ──────────────────────────────────────────────────

pub async fn product_page(State(st): State<AppState>, Path(vm_id): Path<String>) -> Response {
    let Some((_, vm)) = find_vm(&st, &vm_id).await else {
        return (StatusCode::NOT_FOUND, "ВМ не найдена").into_response();
    };
    let tpl = crate::WEB
        .get_file("product.html")
        .map(|f| f.contents_utf8().unwrap_or("").to_string())
        .unwrap_or_default();
    let html = tpl
        .replace("{{VM_ID}}", vm["id"].as_str().unwrap_or(""))
        .replace("{{VM_NAME}}", vm["name"].as_str().unwrap_or(""))
        .replace("{{VM_IP}}", vm["ip"].as_str().unwrap_or(""))
        .replace("{{PRODUCT}}", vm["product"].as_str().unwrap_or(""))
        .replace("{{VERSION}}", vm["version"].as_str().unwrap_or(""))
        .replace("{{CONFIG}}", &vm["config"].to_string());
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        html,
    )
        .into_response()
}

pub async fn healthz(State(st): State<AppState>) -> Response {
    ok(json!({ "ok": true, "running": st.run.running().await }))
}

/// Переключение UI (новый/классический) без перезапуска — cookie на браузер.
pub async fn ui_switch(Json(b): Json<Value>) -> Response {
    let mode = if b["mode"] == "classic" { "classic" } else { "new" };
    let mut res = ok(json!({ "ok": true, "mode": mode }));
    res.headers_mut().append(
        header::SET_COOKIE,
        format!("rl_ui={mode}; Path=/; Max-Age=31536000; SameSite=Lax")
            .parse()
            .unwrap(),
    );
    res
}