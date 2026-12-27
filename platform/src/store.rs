//! Хранилище: SQLite (WAL), документная модель как в прототипе.
//! Наружу — list/get/insert/update/remove/log и подписка на изменения;
//! вызывающий код не знает, что внутри SQLite.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::{json, Value};
use tokio::sync::broadcast;

use crate::util::{now_iso, uid};

pub const COLLECTIONS: [&str; 9] = [
    "workspaces",
    "pipelines",
    "stands",
    "scenarios",
    "runs",
    "integrations",
    "logs",
    "users",
    "sessions",
];
const LOG_LIMIT: usize = 800;

#[derive(Debug, Clone)]
pub enum BusEvent {
    Change {
        kind: String,
        collection: String,
        id: Option<String>,
        doc: Option<Value>,
    },
    Log(Value),
}

impl BusEvent {
    pub fn to_json(&self) -> Value {
        match self {
            Self::Change { kind, collection, id, doc } => {
                let mut m = json!({ "t": "change", "kind": kind, "collection": collection, "id": id });
                // Полные документы рассылаем только для runs (как в прототипе).
                if collection == "runs" {
                    if let Some(d) = doc {
                        m["doc"] = d.clone();
                    }
                }
                m
            }
            Self::Log(entry) => json!({ "t": "log", "entry": entry }),
        }
    }
}

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    pub bus: broadcast::Sender<BusEvent>,
    demo_tokens: Arc<Mutex<HashMap<String, (String, Instant)>>>,
    pve_dir: PathBuf,
}

impl Store {
    pub fn open(file: impl AsRef<Path>) -> Self {
        let file = file.as_ref();
        let mut pve_dir = file.as_os_str().to_os_string();
        pve_dir.push(".pve-lab");
        let pve_dir = PathBuf::from(pve_dir);
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(file).expect("открыть SQLite");
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS docs (
                collection TEXT NOT NULL,
                id TEXT NOT NULL,
                doc TEXT NOT NULL,
                PRIMARY KEY (collection, id)
            );
            CREATE INDEX IF NOT EXISTS idx_docs_collection ON docs(collection);",
        )
        .expect("схема SQLite");
        let (bus, _) = broadcast::channel(512);
        Self { conn: Arc::new(Mutex::new(conn)), bus, demo_tokens: Arc::new(Mutex::new(HashMap::new())), pve_dir }
    }

    pub(crate) fn pve_dir(&self) -> &Path { &self.pve_dir }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        let c = self.conn.lock().unwrap();
        f(&c)
    }

    fn emit(&self, ev: BusEvent) {
        let _ = self.bus.send(ev);
    }

    fn docs(&self, collection: &str) -> Vec<Value> {
        self.with(|c| {
            let mut stmt = c
                .prepare("SELECT doc FROM docs WHERE collection=?1 ORDER BY rowid")
                .unwrap();
            let rows = stmt
                .query_map([collection], |r| r.get::<_, String>(0))
                .unwrap();
            rows.filter_map(|r| r.ok())
                .filter_map(|s| serde_json::from_str(&s).ok())
                .collect()
        })
    }

    fn put(&self, collection: &str, id: &str, doc: &Value) {
        self.with(|c| {
            c.execute(
                "INSERT INTO docs(collection,id,doc) VALUES(?1,?2,?3)
                 ON CONFLICT(collection,id) DO UPDATE SET doc=excluded.doc",
                rusqlite::params![collection, id, doc.to_string()],
            )
            .unwrap();
        });
    }

    pub async fn is_empty(&self) -> bool {
        self.with(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM docs WHERE collection='workspaces'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
                == 0
        })
    }

    pub async fn list(&self, collection: &str, filter: &[(&str, &str)]) -> Vec<Value> {
        self.docs(collection)
            .into_iter()
            .filter(|d| filter.iter().all(|(k, v)| d[*k].as_str() == Some(*v)))
            .collect()
    }

    pub async fn get(&self, collection: &str, id: &str) -> Option<Value> {
        self.with(|c| {
            c.query_row(
                "SELECT doc FROM docs WHERE collection=?1 AND id=?2",
                rusqlite::params![collection, id],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
        })
    }

    pub async fn insert(&self, collection: &str, mut doc: Value) -> Value {
        if doc.get("id").and_then(|v| v.as_str()).is_none() {
            doc["id"] = json!(uid(&collection[..2]));
        }
        if doc.get("createdAt").is_none() {
            doc["createdAt"] = json!(now_iso());
        }
        let id = doc["id"].as_str().unwrap().to_string();
        self.put(collection, &id, &doc);
        self.emit(BusEvent::Change {
            kind: "insert".into(),
            collection: collection.into(),
            id: Some(id),
            doc: Some(doc.clone()),
        });
        doc
    }

    /// Слияние патча под тем же SQLite lock, что и запись: параллельные обновления
    /// вложенных полей больше не перезаписывают друг друга.
    pub async fn update(&self, collection: &str, id: &str, patch: Value) -> Option<Value> {
        let obj = patch.as_object()?;
        self.update_with(collection, id, |next| {
            for (k, v) in obj {
                next[k] = v.clone();
            }
        }).await
    }

    pub async fn update_with(
        &self,
        collection: &str,
        id: &str,
        f: impl FnOnce(&mut Value),
    ) -> Option<Value> {
        let next = self.with(|c| {
            let raw: String = c.query_row(
                "SELECT doc FROM docs WHERE collection=?1 AND id=?2",
                rusqlite::params![collection, id], |r| r.get(0)
            ).ok()?;
            let mut next: Value = serde_json::from_str(&raw).ok()?;
            f(&mut next);
            next["id"] = json!(id);
            next["updatedAt"] = json!(now_iso());
            c.execute("UPDATE docs SET doc=?3 WHERE collection=?1 AND id=?2",
                rusqlite::params![collection, id, next.to_string()]).unwrap();
            Some(next)
        })?;
        self.emit(BusEvent::Change {
            kind: "update".into(), collection: collection.into(),
            id: Some(id.into()), doc: Some(next.clone()),
        });
        Some(next)
    }

    pub async fn remove(&self, collection: &str, id: &str) -> bool {
        let doc = self.with(|c| {
            let raw: String = c.query_row(
                "SELECT doc FROM docs WHERE collection=?1 AND id=?2",
                rusqlite::params![collection, id], |r| r.get(0)
            ).ok()?;
            c.execute("DELETE FROM docs WHERE collection=?1 AND id=?2",
                rusqlite::params![collection, id]).unwrap();
            serde_json::from_str::<Value>(&raw).ok()
        });
        if let Some(doc) = doc {
            self.emit(BusEvent::Change {
                kind: "remove".into(), collection: collection.into(),
                id: Some(id.into()), doc: Some(doc),
            });
            true
        } else {
            false
        }
    }

    /// Краткоживущий доступ к одной демонстрационной ВМ для отдельного Chromium.
    /// Маркер не хранится в SQLite и не выдаётся в списках платформы.
    pub fn issue_demo_token(&self, vm_id: &str) -> String {
        let mut tokens = self.demo_tokens.lock().unwrap();
        let now = Instant::now();
        tokens.retain(|_, (_, expiry)| *expiry > now);
        let token = crate::util::rand_token(32);
        tokens.insert(token.clone(), (vm_id.into(), now + Duration::from_secs(30 * 60)));
        token
    }

    pub fn valid_demo_token(&self, vm_id: &str, token: &str) -> bool {
        self.demo_tokens.lock().unwrap().get(token)
            .is_some_and(|(id, expiry)| id == vm_id && *expiry > Instant::now())
    }

    /// Журнал кольцевым буфером (лимит 800, как в прототипе).
    pub async fn log(&self, mut entry: Value) -> Value {
        if entry.get("id").is_none() {
            entry["id"] = json!(uid("lg"));
        }
        // Записи без workspaceId в старой модели попадали в чужие журналы.
        if entry["workspaceId"].as_str().is_none() {
            let scope = if let Some(run_id) = entry["runId"].as_str() {
                self.get("runs", run_id).await
            } else if let Some(stand_id) = entry["standId"].as_str() {
                self.get("stands", stand_id).await
            } else { None };
            if let Some(scope) = scope { entry["workspaceId"] = scope["workspaceId"].clone(); }
        }
        entry["ts"] = json!(now_iso());
        if entry.get("level").is_none() {
            entry["level"] = json!("info");
        }
        if entry.get("source").is_none() {
            entry["source"] = json!("platform");
        }
        let id = entry["id"].as_str().unwrap().to_string();
        self.with(|c| {
            c.execute(
                "INSERT INTO docs(collection,id,doc) VALUES('logs',?1,?2)",
                rusqlite::params![id, entry.to_string()],
            )
            .unwrap();
            c.execute(
                "DELETE FROM docs WHERE collection='logs' AND id NOT IN
                 (SELECT id FROM docs WHERE collection='logs' ORDER BY rowid DESC LIMIT ?1)",
                [LOG_LIMIT as i64],
            )
            .unwrap();
        });
        self.emit(BusEvent::Log(entry.clone()));
        entry
    }

    pub async fn logs(&self, filter: &[(&str, &str)], limit: usize) -> Vec<Value> {
        let rows: Vec<Value> = self
            .docs("logs")
            .into_iter()
            .filter(|l| filter.iter().all(|(k, v)| l[*k].as_str() == Some(*v)))
            .collect();
        rows.into_iter().rev().take(limit).collect()
    }

    pub async fn reset(&self) {
        self.with(|c| {
            c.execute("DELETE FROM docs", []).unwrap();
        });
        self.emit(BusEvent::Change {
            kind: "reset".into(),
            collection: "*".into(),
            id: None,
            doc: None,
        });
    }
}
#[cfg(test)]
mod regression_tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_updates_do_not_lose_fields() {
        let store = Store::open(":memory:");
        let row = store.insert("stands", json!({"a":0,"b":0})).await;
        let id = row["id"].as_str().unwrap().to_owned();
        let mut jobs = Vec::new();
        for field in ["a", "b"] {
            let store = store.clone();
            let id = id.clone();
            jobs.push(tokio::spawn(async move {
                for _ in 0..50 {
                    store.update_with("stands", &id, |r| {
                        let v = r[field].as_i64().unwrap();
                        r[field] = json!(v + 1);
                    }).await.unwrap();
                }
            }));
        }
        for j in jobs { j.await.unwrap(); }
        let row = store.get("stands", &id).await.unwrap();
        assert_eq!(row["a"], 50);
        assert_eq!(row["b"], 50);
    }

    #[test]
    fn demo_tokens_are_scoped_to_vm() {
        let store = Store::open(":memory:");
        let token = store.issue_demo_token("vm1");
        assert!(store.valid_demo_token("vm1", &token));
        assert!(!store.valid_demo_token("vm2", &token));
        assert!(!store.valid_demo_token("vm1", "unknown"));
    }
}
