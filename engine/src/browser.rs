//! Браузер: поиск Chromium, запуск headless с CDP, страницы-цели, уборка.
//! Один браузер на процесс; страницы создаются через Target.createTarget + attachToTarget.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::cdp::{Cdp, CdpError};

/// Поиск Chromium: env RL_CHROMIUM → кэш ms-playwright → системные пути → PATH.
pub fn find_chromium() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("RL_CHROMIUM") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        roots.push(Path::new(&local).join("ms-playwright"));
    }
    if let Ok(home) = std::env::var("HOME") {
        roots.push(Path::new(&home).join(".cache/ms-playwright"));
    }
    if let Ok(userprofile) = std::env::var("USERPROFILE") {
        roots.push(Path::new(&userprofile).join("AppData/Local/ms-playwright"));
    }
    let mut best: Option<(String, PathBuf)> = None;
    for root in roots {
        let entries = match std::fs::read_dir(&root) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with("chromium-") {
                continue;
            }
            let dir = entry.path();
            for sub in [
                "chrome-win64/chrome.exe",
                "chrome-win/chrome.exe",
                "chrome-linux/chrome",
                "chrome-linux64/chrome",
            ] {
                let exe = dir.join(sub);
                if exe.is_file() {
                    let better = best.as_ref().map(|(n, _)| name > *n).unwrap_or(true);
                    if better {
                        best = Some((name.clone(), exe));
                    }
                }
            }
        }
    }
    if let Some((_, exe)) = best {
        return Some(exe);
    }

    let candidates = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/google-chrome",
        "/usr/bin/google-chrome-stable",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    for name in [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "chrome",
        "headless_shell",
    ] {
        if let Ok(p) = which(name) {
            return Some(p);
        }
    }
    None
}

fn which(name: &str) -> Result<PathBuf, ()> {
    let path = std::env::var("PATH").map_err(|_| ())?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(name);
        if p.is_file() {
            return Ok(p);
        }
        #[cfg(windows)]
        {
            let p = dir.join(format!("{name}.exe"));
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    Err(())
}

pub struct Browser {
    child: Child,
    pid: u32,
    pub cdp: Arc<Cdp>,
    user_data_dir: PathBuf,
}

pub struct Page {
    pub cdp: Arc<Cdp>,
    pub target_id: String,
    context_id: String,
    pub session_id: String,
}

impl Page {
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.cdp
            .call_session(&self.session_id, method, params)
            .await
    }

    pub async fn navigate(&self, url: &str) -> Result<(), CdpError> {
        let result = self.call("Page.navigate", json!({ "url": url })).await?;
        if let Some(error) = result["errorText"].as_str() { return Err(CdpError::Protocol(error.to_owned())); }
        Ok(())
    }

    /// Runtime.evaluate с returnByValue; исключения страницы становятся ошибкой.
    pub async fn evaluate(&self, expr: &str) -> Result<Value, CdpError> {
        let r = self
            .call(
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }),
            )
            .await?;
        if let Some(ex) = r.get("exceptionDetails") {
            let text = ex
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(|d| d.as_str())
                .or_else(|| ex.get("text").and_then(|t| t.as_str()))
                .unwrap_or("исключение в странице");
            return Err(CdpError::Protocol(text.to_string()));
        }
        Ok(r.get("result")
            .and_then(|x| x.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// Ждём domcontentloaded (interactive/complete), как waitUntil в прототипе.
    pub async fn wait_ready(&self, timeout: Duration) -> Result<(), CdpError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let state = tokio::time::timeout(remaining, self.evaluate("document.readyState"))
                .await.ok().and_then(Result::ok)
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default();
            if state == "interactive" || state == "complete" {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(CdpError::Timeout("загрузка страницы".into()));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn close(&self) {
        let _ = self
            .cdp
            .call("Target.disposeBrowserContext", json!({ "browserContextId": self.context_id }))
            .await;
    }
}

impl Browser {
    pub async fn launch() -> Result<Self, CdpError> {
        let exe = find_chromium()
            .ok_or_else(|| CdpError::Protocol("Chromium не найден (задайте RL_CHROMIUM)".into()))?;
        let user_data_dir = std::env::temp_dir().join(format!(
            "rl-engine-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&user_data_dir).map_err(|e| CdpError::Transport(e.to_string()))?;

        let mut cmd = Command::new(&exe);
        cmd.args([
            "--headless=new",
            "--remote-debugging-port=0",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-dev-shm-usage",
            "--disable-gpu",
            "--renderer-process-limit=2",
            "--disable-background-networking",
            "--disable-extensions",
        ])
        .arg(format!("--user-data-dir={}", user_data_dir.display()))
        .arg("about:blank")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

        if std::env::var("RL_CHROMIUM_NO_SANDBOX").as_deref() == Ok("1") { cmd.arg("--no-sandbox"); }

        // Отдельная группа процессов: на Unix добиваем всё дерево Chromium.
        #[cfg(unix)]
        cmd.process_group(0);

        let mut child = cmd
            .spawn()
            .map_err(|e| CdpError::Transport(format!("запуск Chromium: {e}")))?;
        let pid = child
            .id()
            .ok_or_else(|| CdpError::Transport("нет pid Chromium".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| CdpError::Transport("нет stderr Chromium".into()))?;
        let mut lines = BufReader::new(stderr).lines();

        let ws_url = tokio::time::timeout(Duration::from_secs(30), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(rest) = line.split("DevTools listening on ").nth(1) {
                    return Some(rest.trim().to_string());
                }
            }
            None
        })
        .await
        .map_err(|_| CdpError::Timeout("запуск Chromium".into()))?
        .ok_or_else(|| CdpError::Transport("Chromium не сообщил DevTools ws".into()))?;

        // Chromium продолжает писать stderr после запуска. Дренируем pipe,
        // иначе заполненный буфер может заблокировать сам Chromium.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        let cdp = Arc::new(Cdp::connect(&ws_url).await?);
        Ok(Self {
            child,
            pid,
            cdp,
            user_data_dir,
        })
    }

    /// Новая страница: about:blank, домены Page и Runtime включены.
    pub async fn new_page(&self) -> Result<Page, CdpError> {
        let ctx = self.cdp.call("Target.createBrowserContext", json!({})).await?;
        let context_id = ctx["browserContextId"].as_str().ok_or_else(|| CdpError::Protocol("нет browserContextId".into()))?.to_owned();
        // Раздельные cookie/storage на каждую запись и прогон.
        let result = async {
            let t = self.cdp.call("Target.createTarget", json!({ "url": "about:blank", "browserContextId": context_id })).await?;
            let target_id = t["targetId"].as_str().ok_or_else(|| CdpError::Protocol("нет targetId".into()))?.to_owned();
            let a = self.cdp.call("Target.attachToTarget", json!({ "targetId": target_id, "flatten": true })).await?;
            let session_id = a["sessionId"].as_str().ok_or_else(|| CdpError::Protocol("нет sessionId".into()))?.to_owned();
            let page = Page { cdp: self.cdp.clone(), target_id, session_id, context_id: context_id.clone() };
            page.call("Page.enable", json!({})).await?;
            page.call("Runtime.enable", json!({})).await?;
            page.call("Emulation.setDeviceMetricsOverride", json!({ "width": 1920, "height": 1080, "deviceScaleFactor": 1, "mobile": false })).await?;
            Ok(page)
        }.await;
        if result.is_err() { let _ = self.cdp.call("Target.disposeBrowserContext", json!({ "browserContextId": context_id })).await; }
        result
    }

    pub async fn close(&mut self) {
        self.cdp.close();
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        // Chromium плодит дочерние процессы — добиваем всё дерево.
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &self.pid.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
        let _ = std::fs::remove_dir_all(&self.user_data_dir);
    }
}
