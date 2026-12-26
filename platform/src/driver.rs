//! Адаптер гипервизора. Сейчас — симуляция Proxmox VE (порт hypervisor.js).
//! Контракт намеренно совпадает с реальным драйвером: {ok, ms, output}.
//! Настоящий core/ подключается вызовом proxmox_lab.py через JSON-stdin
//! (stdin {settings, auth} → stdout {ok, ...}) без изменения движка выполнения.

use std::time::Duration;

use rand::Rng;
use serde_json::{json, Value};

pub const MODE: &str = "simulation";

pub struct HvResult {
    pub ok: bool,
    pub ms: u64,
    pub output: String,
    pub simulated: bool,
}

impl HvResult {
    pub fn to_json(&self) -> Value {
        json!({ "ok": self.ok, "ms": self.ms, "output": self.output, "simulated": self.simulated })
    }
}

struct Op {
    api: &'static str,
    min: u64,
    max: u64,
    out: &'static str,
}

const OPS: &[(&str, Op)] = &[
    ("Создать ВМ на гипервизоре", Op { api: "POST /nodes/{node}/qemu", min: 700, max: 1400, out: "VM {vm} создана (4 vCPU / 8 ГБ / 60 ГБ)" }),
    ("Подключить ISO и загрузиться", Op { api: "PUT /nodes/{node}/qemu/{vmid}/config", min: 600, max: 1200, out: "ide2: local:iso/pam-24.4.0-x86_64.iso,media=cdrom\nboot: order=ide2;scsi0" }),
    ("Подтвердить установку в консоли", Op { api: "POST /nodes/{node}/qemu/{vmid}/sendkey", min: 400, max: 900, out: "sendkey ret\nsendkey ret  # установка запущена без параметров" }),
    ("Настроить сеть по DHCP", Op { api: "GET /nodes/{node}/qemu/{vmid}/agent/network-get-interfaces", min: 500, max: 1100, out: "eth0: адрес получен по DHCP" }),
    ("Дождаться первой загрузки", Op { api: "GET /nodes/{node}/qemu/{vmid}/status/current", min: 1200, max: 2200, out: "status: running, uptime: 42s, guest-agent: online" }),
    ("Скопировать дистрибутив на ВМ", Op { api: "scp", min: 700, max: 1300, out: "pam-24.4.0.tar.gz  100%  412MB  38.2MB/s" }),
    ("Установить пакет продукта", Op { api: "ssh: dpkg -i", min: 1300, max: 2400, out: "Selecting previously unselected package pam.\nSetting up pam (24.4.0) ...\nCreated symlink /etc/systemd/system/multi-user.target.wants/pam.service" }),
    ("Запустить службу", Op { api: "ssh: systemctl start pam", min: 400, max: 900, out: "active (running) since now; Main PID: 1187" }),
    ("Проверить доступность веб-интерфейса", Op { api: "GET https://{vm}/setup", min: 400, max: 900, out: "HTTP/1.1 200 OK · мастер первоначальной настройки доступен" }),
    ("Создать снапшот перед обновлением", Op { api: "POST /nodes/{node}/qemu/{vmid}/snapshot", min: 800, max: 1500, out: "snapshot \"pre-upgrade\" создан" }),
    ("Загрузить новый дистрибутив", Op { api: "scp", min: 700, max: 1200, out: "pam-24.4.0.tar.gz  100%  412MB" }),
    ("Выполнить обновление", Op { api: "ssh: pam-upgrade", min: 1400, max: 2600, out: "Обновление 24.3.0 → 24.4.0\nМиграция схемы БД: 12 шагов, ok\nКонфигурация сохранена" }),
    ("Перезапустить службу", Op { api: "ssh: systemctl restart pam", min: 500, max: 1000, out: "active (running); версия 24.4.0" }),
];

pub async fn perform(title: &str, vm_name: &str) -> HvResult {
    let Some(op) = OPS.iter().find(|(t, _)| *t == title).map(|(_, o)| o) else {
        return HvResult { ok: false, ms: 0, output: format!("Неизвестная операция гипервизора: {title}"), simulated: true };
    };
    let ms = rand::thread_rng().gen_range(op.min..=op.max);
    tokio::time::sleep(Duration::from_millis(ms)).await;
    let body = op.out.replace("{vm}", vm_name);
    HvResult { ok: true, ms, output: format!("{}\n{}", op.api, body), simulated: true }
}

/// Контракт реального драйвера (пригодится при подключении core/).
pub struct DriverCall {
    pub action: String,
    pub settings: Value,
    pub auth: Value,
}

impl DriverCall {
    pub fn stdin_json(&self) -> Value {
        json!({ "settings": self.settings, "auth": self.auth })
    }
}