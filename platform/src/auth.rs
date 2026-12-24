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
    let users = store.list("users", &[]).await;
    let user = users.iter().find(|u| u["name"].as_str() == Some(name))?;
    if !verify_password(password, user["passHash"].as_str()?) {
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

pub async fn change_password(store: &Store, user_id: &str, current: &str, next: &str) -> Result<(), String> {
    let user = store.get("users", user_id).await.ok_or("пользователь не найден")?;
    if !verify_password(current, user["passHash"].as_str().unwrap_or("")) {
        return Err("текущий пароль неверен".into());
    }
    if next.len() < 8 {
        return Err("новый пароль должен быть не короче 8 символов".into());
    }
    store
        .update("users", user_id, json!({ "passHash": hash_password(next) }))
        .await;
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

pub fn set_cookie_header(sid: &str) -> String {
    format!("{COOKIE}={sid}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_TTL_SECS}")
}

pub fn clear_cookie_header() -> String {
    format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}