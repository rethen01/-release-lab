//! Release Lab: один бинарник + SQLite + Chromium. Запуск: ./release-lab

use std::sync::Arc;

use platform::{build_router, recorder::RecorderHub, runengine::RunEngine, seed, store::Store, AppState};
use tokio::sync::OnceCell;

#[tokio::main]
async fn main() {
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8020);
    let db = std::env::var("RL_DB").unwrap_or_else(|_| "data/release-lab.db".into());
    let base = std::env::var("RL_BASE").unwrap_or_else(|_| format!("http://127.0.0.1:{port}"));

    let store = Store::open(&db);
    if store.is_empty().await {
        seed::seed(&store).await;
        println!("Созданы демонстрационные данные. Начальные учётки (смените пароль в настройках):");
        for (name, _, pass) in seed::INITIAL_ACCOUNTS {
            println!("  {name} / {pass}");
        }
    }

    let browser = Arc::new(OnceCell::new());
    let run = RunEngine::new(store.clone(), base.clone(), browser.clone());
    let hub = RecorderHub::new(browser.clone(), base.clone());
    let st = AppState { store, run, hub, browser };
    let app = build_router(st);

    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .expect("порт занят");
    println!("Release Lab → http://0.0.0.0:{port}");
    axum::serve(listener, app).await.unwrap();
}