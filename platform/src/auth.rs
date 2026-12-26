//! Авторизация (фаза 3): три учётки, Argon2id, сессии в cookie, CSRF.
//! Роли в пространствах: owner / editor / viewer; пространства общие.

use argon2::password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use serde_json::{json, Value};

use crate::store::Store;
use crate::util::{now_iso, rand_token};

pub const COOKIE: &str = "rl_sid";
const SESSION_TTL_SECS: i64 = 7 * 24 * 3600;

pub fn hash_password(password: &str) -> String {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .expect("argon2id hash")
        .to_string()
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(h) => Argon2::default().verify_password(password.as_bytes(), &h).is_ok(),
        Err(_) => false,
    }
}

#[derive(Clone)]
pub struct Session {
    pub sid: String,
    pub csrf: String,
    pub user_id: String,
    pub name: String,
    pub display: String,
}

fn expires_at() -> String {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    crate::util::iso_from_unix(d.as_secs() as i64 + SESSION_TTL_SECS, 0)
}

pub async fn login(store: &Store, name: &str, password: &str) -> Option<Session> {
    if name.len() > 128 || password.len() > 1024 { return None; }
    let users = store.list("users", &[]).await;
    let user = users.iter().find(|u| u["name"].as_str() == Some(name))?;
    let candidate = password.to_owned();
    let hash = user["passHash"].as_str()?.to_owned();
    if !tokio::task::spawn_blocking(move || verify_password(&candidate, &hash)).await.ok()? {
        return None;
    }
    let sid = rand_token(24);
    let csrf = rand_token(16);
    store
        .insert(
            "sessions",
            json!({ "id": sid, "userId": user["id"], "csrf": csrf, "expiresAt": expires_at() }),
        )
        .await;
    Some(Session {
        sid,
        csrf,
        user_id: user["id"].as_str().unwrap().to_string(),
        name: name.to_string(),
        display: user["displayName"].as_str().unwrap_or(name).to_string(),
    })
}

pub async fn session_user(store: &Store, sid: &str) -> Option<Session> {
    let s = store.get("sessions", sid).await?;
    if s["expiresAt"].as_str().unwrap_or("") < now_iso().as_str() {
        store.remove("sessions", sid).await;
        return None;
    }
    let user = store.get("users", s["userId"].as_str()?).await?;
    Some(Session {
        sid: sid.to_string(),
        csrf: s["csrf"].as_str().unwrap_or("").to_string(),
        user_id: user["id"].as_str().unwrap().to_string(),
        name: user["name"].as_str().unwrap_or("").to_string(),
        display: user["displayName"].as_str().unwrap_or("").to_string(),
    })
}

pub async fn logout(store: &Store, sid: &str) {
    store.remove("sessions", sid).await;
}

pub async fn change_password(store: &Store, user_id: &str, sid: &str, current: &str, next: &str) -> Result<(), String> {
    let user = store.get("users", user_id).await.ok_or("пользователь не найден")?;
    if current.len() > 1024 || next.len() > 1024 { return Err("слишком длинный пароль".into()); }
    let candidate = current.to_owned();
    let old_hash = user["passHash"].as_str().unwrap_or("").to_owned();
    if !tokio::task::spawn_blocking(move || verify_password(&candidate, &old_hash)).await.map_err(|_| "ошибка проверки пароля")? {
        return Err("текущий пароль неверен".into());
    }
    if next.len() < 8 {
        return Err("новый пароль должен быть не короче 8 символов".into());
    }
    let next = next.to_owned();
    let hash = tokio::task::spawn_blocking(move || hash_password(&next)).await.map_err(|_| "ошибка хеширования")?;
    store.update("users", user_id, json!({ "passHash": hash })).await.ok_or("пользователь не найден")?;
    for session in store.list("sessions", &[("userId", user_id)]).await {
        if let Some(other) = session["id"].as_str() { if other != sid { store.remove("sessions", other).await; } }
    }
    Ok(())
}

/// Роль пользователя в пространстве: owner / editor / viewer, либо None (нет доступа).
pub fn role_in(workspace: &Value, name: &str) -> Option<String> {
    workspace["members"]
        .as_array()?
        .iter()
        .find(|m| m["name"].as_str() == Some(name))
        .map(|m| m["role"].as_str().unwrap_or("viewer").to_string())
}

pub fn can_edit(role: Option<&str>) -> bool {
    matches!(role, Some("owner") | Some("editor"))
}

pub fn sid_from_cookie(header: Option<&str>) -> Option<String> {
    let header = header?;
    for part in header.split(';') {
        let mut kv = part.trim().splitn(2, '=');
        if kv.next() == Some(COOKIE) {
            return kv.next().map(String::from);
        }
    }
    None
}

fn secure_cookie() -> &'static str { if std::env::var("RL_COOKIE_SECURE").as_deref() == Ok("1") { "; Secure" } else { "" } }

pub fn set_cookie_header(sid: &str) -> String {
    format!("{COOKIE}={sid}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_TTL_SECS}{}", secure_cookie())
}

pub fn clear_cookie_header() -> String {
    format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{}", secure_cookie())
}