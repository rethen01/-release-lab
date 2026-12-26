//! Демонстрационные данные — порт seed.js прототипа, структура 1-в-1.
//! Плюс три учётки (фаза 3): ivk / a.petrov / m.sidorova.

use serde_json::{json, Value};

use crate::store::Store;
use crate::util::{iso_from_unix, now_iso};

pub fn web_steps(with_params: bool) -> Value {
    let t = |v: &str| json!({ "strategy": "testid", "value": v });
    let fill = |testid: &str, title: &str, param: &str, value: &str| -> Value {
        let mut s = json!({ "type": "fill", "locator": t(testid), "title": title });
        if with_params {
            s["param"] = json!(param);
        } else {
            s["value"] = json!(value);
        }
        s
    };
    json!([
        fill("hostname", "Заполнить «Имя узла (Hostname)»", "hostname", "collector-01"),
        fill("domain-controller", "Заполнить «IP контроллера домена»", "domain_controller", "10.20.1.10"),
        { "type": "fill", "locator": t("domain-name"), "title": "Заполнить «Домен»", "value": "lab.example.local" },
        fill("management-server", "Заполнить «Сервер управления»", "management_server", "10.20.1.20"),
        { "type": "check", "locator": t("use-tls"), "title": "Отметить «Использовать TLS»" },
        { "type": "click", "locator": t("save"), "title": "Нажать «Сохранить настройки»" }
    ])
}

pub fn default_params() -> Value {
    json!([
        { "key": "hostname", "label": "Имя узла", "example": "collector-01", "secret": false },
        { "key": "domain_controller", "label": "IP контроллера домена", "example": "10.20.1.10", "secret": false },
        { "key": "management_server", "label": "Сервер управления", "example": "10.20.1.20", "secret": false },
        { "key": "admin_password", "label": "Пароль администратора", "example": "", "secret": true }
    ])
}

fn vm(name: &str, role: &str, ip: &str, config: Value) -> Value {
    json!({
        "id": crate::util::uid("vm"), "name": name, "role": role, "ip": ip,
        "os": "Debian 12", "status": "running", "cpu": 4, "ram": 8192, "disk": 60,
        "product": if role == "mgmt" { "PAM Server" } else { "PAM Collector" },
        "version": "24.4.0", "config": config
    })
}

fn cfg(hostname: &str, dc: &str, domain: &str, region: &str, mgmt: &str, tls: bool, configured: bool) -> Value {
    json!({ "hostname": hostname, "domainController": dc, "domain": domain, "region": region, "managementServer": mgmt, "tls": tls, "configured": configured })
}

fn stage(id: &str, kind: &str, name: &str, steps: Value) -> Value {
    json!({ "id": id, "type": kind, "name": name, "steps": steps })
}

fn hv_steps(titles: &[&str]) -> Value {
    Value::Array(titles.iter().map(|t| json!({ "type": "hv", "title": t })).collect())
}

/// Начальные пароли учёток. Показываются в консоли при первом запуске; сменить — в настройках.
pub const INITIAL_ACCOUNTS: [(&str, &str, &str); 3] = [
    ("ivk", "Иван К.", "ivk-lab-24"),
    ("a.petrov", "А. Петров", "petrov-lab-24"),
    ("m.sidorova", "М. Сидорова", "sidorova-lab-24"),
];

/// Фиксированные учётки оставлены только для воспроизводимых интеграционных тестов.
pub async fn seed(store: &Store) {
    seed_with_accounts(store, &INITIAL_ACCOUNTS).await;
}

pub async fn seed_with_accounts(store: &Store, accounts: &[(&str, &str, &str)]) {
    let lab = store
        .insert(
            "workspaces",
            json!({ "id": "ws_lab", "name": "Лаборатория", "kind": "lab", "shared": false,
                "members": [{ "name": "ivk", "role": "owner" }] }),
        )
        .await;
    let acc = store
        .insert(
            "workspaces",
            json!({ "id": "ws_acc", "name": "Приёмка 24.4", "kind": "acceptance", "shared": true, "release": "24.4.0",
                "members": [{ "name": "ivk", "role": "owner" }, { "name": "a.petrov", "role": "editor" }, { "name": "m.sidorova", "role": "editor" }] }),
        )
        .await;

    let mgmt = vm("pam-mgmt-01", "mgmt", "10.20.1.20", cfg("pam-mgmt-01", "10.20.1.10", "lab.example.local", "msk", "", true, true));
    let c1 = vm("collector-01", "collector", "10.20.1.21", cfg("collector-01", "10.20.1.10", "lab.example.local", "msk", "10.20.1.20", true, true));
    let c2 = vm("collector-02", "collector", "10.20.1.22", cfg("collector-02", "", "", "msk", "", false, false));
    let s1 = store
        .insert(
            "stands",
            json!({ "workspaceId": lab["id"], "name": "lab-pam-full", "product": "PAM", "version": "24.4.0", "status": "ready",
                "host": "pve-01.lab.local", "iso": "pam-24.4.0-x86_64.iso", "vms": [mgmt, c1.clone(), c2.clone()],
                "links": [{ "from": c1["id"], "to": mgmt["id"], "label": "управление" }, { "from": c2["id"], "to": mgmt["id"], "label": "управление" }],
                "note": "Полный контур: сервер управления и два коллектора" }),
        )
        .await;

    let solo = vm("collector-solo", "collector", "10.20.2.31", cfg("collector-solo", "", "", "msk", "", false, false));
    let s2 = store
        .insert(
            "stands",
            json!({ "workspaceId": lab["id"], "name": "lab-collector-solo", "product": "PAM", "version": "24.4.0", "status": "ready",
                "host": "pve-02.lab.local", "iso": "pam-24.4.0-x86_64.iso", "vms": [solo], "links": [],
                "note": "Один коллектор для проверки записи сценариев" }),
        )
        .await;

    let a1 = vm("acc-mgmt", "mgmt", "10.30.1.20", cfg("acc-mgmt", "10.30.1.10", "accept.local", "spb", "", true, true));
    let a2 = vm("acc-collector-01", "collector", "10.30.1.21", cfg("acc-collector-01", "10.30.1.10", "accept.local", "spb", "10.30.1.20", true, true));
    let mut a3 = vm("acc-collector-02", "collector", "10.30.1.22", cfg("acc-collector-02", "", "", "spb", "", false, false));
    a3["status"] = json!("error");
    let s3 = store
        .insert(
            "stands",
            json!({ "workspaceId": acc["id"], "name": "acc-clean-24.4", "product": "PAM", "version": "24.4.0", "status": "error",
                "host": "pve-acc.lab.local", "iso": "pam-24.4.0-x86_64.iso", "vms": [a1, a2.clone(), a3],
                "links": [{ "from": a2["id"], "to": a1["id"], "label": "управление" }, { "from": a3["id"], "to": a1["id"], "label": "управление" }],
                "note": "Чистая установка релиза 24.4.0" }),
        )
        .await;

    let mut u1 = vm("acc-up-mgmt", "mgmt", "10.30.2.20", cfg("acc-up-mgmt", "10.30.2.10", "accept.local", "nsk", "", true, true));
    u1["version"] = json!("24.3.0");
    let mut u2 = vm("acc-up-collector", "collector", "10.30.2.21", cfg("acc-up-collector", "10.30.2.10", "accept.local", "nsk", "10.30.2.20", true, true));
    u2["version"] = json!("24.3.0");
    let _s4 = store
        .insert(
            "stands",
            json!({ "workspaceId": acc["id"], "name": "acc-upgrade-24.3", "product": "PAM", "version": "24.3.0", "status": "ready",
                "host": "pve-acc.lab.local", "iso": "pam-24.3.0-x86_64.iso", "vms": [u1, u2],
                "links": [{ "from": u2["id"], "to": u1["id"], "label": "управление" }],
                "note": "Обновление с предыдущей версии" }),
        )
        .await;

    let params = default_params();
    let sc_clean = store
        .insert(
            "scenarios",
            json!({ "workspaceId": lab["id"], "name": "Чистая установка PAM", "product": "PAM", "version": "24.4.0",
                "description": "Установка ОС, установка продукта, первоначальная настройка через веб-интерфейс",
                "params": params,
                "stages": [
                    stage("st_os", "os", "Установка ОС", hv_steps(&["Создать ВМ на гипервизоре", "Подключить ISO и загрузиться", "Подтвердить установку в консоли", "Настроить сеть по DHCP", "Дождаться первой загрузки"])),
                    stage("st_prod", "product", "Установка продукта", hv_steps(&["Скопировать дистрибутив на ВМ", "Установить пакет продукта", "Запустить службу", "Проверить доступность веб-интерфейса"])),
                    stage("st_conf", "config", "Первоначальная настройка", web_steps(true))
                ] }),
        )
        .await;
    let _sc_collect = store
        .insert(
            "scenarios",
            json!({ "workspaceId": lab["id"], "name": "Первичная настройка коллектора", "product": "PAM", "version": "24.4.0",
                "description": "Только веб-настройка: записано рекордером, значения вынесены в параметры", "allowedRoles": ["collector"],
                "params": params, "stages": [stage("st_conf", "config", "Первоначальная настройка", web_steps(true))] }),
        )
        .await;
    let _sc_upgrade = store
        .insert(
            "scenarios",
            json!({ "workspaceId": acc["id"], "name": "Обновление с предыдущей версии", "product": "PAM", "version": "24.4.0",
                "description": "Обновление продукта и проверка веб-интерфейса после обновления",
                "params": params,
                "stages": [
                    stage("st_up", "product", "Обновление продукта", hv_steps(&["Создать снапшот перед обновлением", "Загрузить новый дистрибутив", "Выполнить обновление", "Перезапустить службу"])),
                    stage("st_conf", "config", "Проверка настройки", web_steps(true))
                ] }),
        )
        .await;

    // История: успешный прогон и прогон с ошибкой на этапе настройки.
    let ago = |m: i64| {
        let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        iso_from_unix(d.as_secs() as i64 - m * 60, 0)
    };
    let ok_hv = |titles: &[(&str, u64)]| -> Value {
        Value::Array(titles.iter().map(|(t, ms)| json!({ "title": t, "status": "ok", "ms": ms })).collect())
    };
    store
        .insert(
            "runs",
            json!({ "workspaceId": lab["id"], "standId": s1["id"], "scenarioId": sc_clean["id"], "scenarioName": sc_clean["name"],
                "status": "ok", "startedAt": ago(182), "finishedAt": ago(174), "trigger": "ivk",
                "values": { "hostname": "collector-01", "domain_controller": "10.20.1.10", "management_server": "10.20.1.20" },
                "stages": [
                    { "id": "st_os", "name": "Установка ОС", "status": "ok", "startedAt": ago(182), "finishedAt": ago(179),
                      "steps": ok_hv(&[("Создать ВМ на гипервизоре", 4200), ("Подключить ISO и загрузиться", 8100), ("Подтвердить установку в консоли", 1500), ("Настроить сеть по DHCP", 2600), ("Дождаться первой загрузки", 31000)]) },
                    { "id": "st_prod", "name": "Установка продукта", "status": "ok", "startedAt": ago(179), "finishedAt": ago(176),
                      "steps": ok_hv(&[("Скопировать дистрибутив на ВМ", 12000), ("Установить пакет продукта", 44000), ("Запустить службу", 3000), ("Проверить доступность веб-интерфейса", 2100)]) },
                    { "id": "st_conf", "name": "Первоначальная настройка", "status": "ok", "startedAt": ago(176), "finishedAt": ago(174),
                      "steps": web_steps(true).as_array().unwrap().iter().map(|s| json!({ "title": s["title"], "status": "ok", "ms": 400 })).collect::<Vec<_>>() }
                ] }),
        )
        .await;
    store
        .insert(
            "runs",
            json!({ "workspaceId": acc["id"], "standId": s3["id"], "scenarioId": sc_clean["id"], "scenarioName": sc_clean["name"],
                "status": "error", "startedAt": ago(46), "finishedAt": ago(41), "trigger": "a.petrov",
                "values": { "hostname": "acc-collector-02", "domain_controller": "10.30.1.10", "management_server": "10.30.1.20" },
                "stages": [
                    { "id": "st_os", "name": "Установка ОС", "status": "ok", "startedAt": ago(46), "finishedAt": ago(44),
                      "steps": ok_hv(&[("Создать ВМ на гипервизоре", 5100), ("Подключить ISO и загрузиться", 9000), ("Подтвердить установку в консоли", 1400), ("Настроить сеть по DHCP", 2800), ("Дождаться первой загрузки", 29000)]) },
                    { "id": "st_prod", "name": "Установка продукта", "status": "ok", "startedAt": ago(44), "finishedAt": ago(42),
                      "steps": ok_hv(&[("Скопировать дистрибутив на ВМ", 11000), ("Установить пакет продукта", 40000), ("Запустить службу", 2800), ("Проверить доступность веб-интерфейса", 2400)]) },
                    { "id": "st_conf", "name": "Первоначальная настройка", "status": "error", "startedAt": ago(42), "finishedAt": ago(41),
                      "steps": [
                        { "title": "Заполнить «Имя узла (Hostname)»", "status": "ok", "ms": 320 },
                        { "title": "Заполнить «IP контроллера домена»", "status": "ok", "ms": 280 },
                        { "title": "Заполнить «Домен»", "status": "ok", "ms": 260 },
                        { "title": "Заполнить «Сервер управления»", "status": "error", "ms": 8000,
                          "error": "Таймаут: элемент management-server не появился за 8000 мс",
                          "output": "locator(waitFor) → timeout 8000ms\n  waiting for getByTestId('management-server')\n  page: https://acc-collector-02.lab.local/setup" },
                        { "title": "Отметить «Использовать TLS»", "status": "skipped" },
                        { "title": "Нажать «Сохранить настройки»", "status": "skipped" }
                      ] }
                ] }),
        )
        .await;

    store.insert("integrations", json!({ "workspaceId": lab["id"], "kind": "proxmox", "name": "Proxmox VE · лаборатория", "url": "https://pve-01.lab.local:8006", "node": "pve-01", "status": "connected", "mode": "simulation", "note": "Прототип работает в режиме симуляции: реальные ВМ не создаются" })).await;
    store.insert("integrations", json!({ "workspaceId": lab["id"], "kind": "grafana", "name": "Grafana · логи стендов", "url": "", "status": "disabled", "mode": "simulation", "note": "Не подключена. Из карточки стенда будет открываться дашборд с фильтром по стенду" })).await;
    store.insert("integrations", json!({ "workspaceId": acc["id"], "kind": "proxmox", "name": "Proxmox VE · приёмка", "url": "https://pve-acc.lab.local:8006", "node": "pve-acc", "status": "connected", "mode": "simulation" })).await;
    store.insert("integrations", json!({ "workspaceId": acc["id"], "kind": "grafana", "name": "Grafana · приёмка", "url": "https://grafana.lab.local/d/stands", "status": "connected", "mode": "simulation" })).await;

    // Учётки (фаза 3): Argon2id-хеши начальных паролей.
    for &(name, display, pass) in accounts {
        let hash = crate::auth::hash_password(pass);
        store
            .insert(
                "users",
                json!({ "id": crate::util::uid("us"), "name": name, "displayName": display, "passHash": hash, "createdAt": now_iso() }),
            )
            .await;
    }

    store.log(json!({ "level": "info", "source": "platform", "text": "Пространства и демонстрационные стенды созданы" })).await;
    store.log(json!({ "level": "error", "source": "run", "workspaceId": acc["id"], "standId": s3["id"], "text": "Первоначальная настройка: таймаут на шаге «Сервер управления»" })).await;
}