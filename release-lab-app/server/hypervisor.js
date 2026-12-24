/**
 * Адаптер гипервизора. В прототипе — симуляция Proxmox VE.
 * Интерфейс намеренно совпадает с тем, что понадобится для реального API:
 * каждый метод возвращает {ok, ms, output} и пишет вывод в журнал выполнения.
 *
 * Чтобы подключить настоящий Proxmox, достаточно заменить реализацию методов
 * на вызовы /api2/json/... — движок выполнения менять не придётся.
 */
const store = require('./store');

const sleep = ms => new Promise(r => setTimeout(r, ms));
const rnd = (a, b) => Math.round(a + Math.random() * (b - a));

/** Название шага → операция гипервизора. Порядок не важен, важны имена. */
const OPS = {
  'Создать ВМ на гипервизоре': { api: 'POST /nodes/{node}/qemu', min: 700, max: 1400, out: v => `task UPID:pve:000${rnd(1000, 9999)}: VM ${v} создана (4 vCPU / 8 ГБ / 60 ГБ)` },
  'Подключить ISO и загрузиться': { api: 'PUT /nodes/{node}/qemu/{vmid}/config', min: 600, max: 1200, out: () => 'ide2: local:iso/pam-24.4.0-x86_64.iso,media=cdrom\nboot: order=ide2;scsi0' },
  'Подтвердить установку в консоли': { api: 'POST /nodes/{node}/qemu/{vmid}/sendkey', min: 400, max: 900, out: () => 'sendkey ret\nsendkey ret  # установка запущена без параметров' },
  'Настроить сеть по DHCP': { api: 'GET /nodes/{node}/qemu/{vmid}/agent/network-get-interfaces', min: 500, max: 1100, out: v => `eth0: адрес получен по DHCP` },
  'Дождаться первой загрузки': { api: 'GET /nodes/{node}/qemu/{vmid}/status/current', min: 1200, max: 2200, out: () => 'status: running, uptime: 42s, guest-agent: online' },
  'Скопировать дистрибутив на ВМ': { api: 'scp', min: 700, max: 1300, out: () => 'pam-24.4.0.tar.gz  100%  412MB  38.2MB/s' },
  'Установить пакет продукта': { api: 'ssh: dpkg -i', min: 1300, max: 2400, out: () => 'Selecting previously unselected package pam.\nSetting up pam (24.4.0) ...\nCreated symlink /etc/systemd/system/multi-user.target.wants/pam.service' },
  'Запустить службу': { api: 'ssh: systemctl start pam', min: 400, max: 900, out: () => 'active (running) since now; Main PID: 1187' },
  'Проверить доступность веб-интерфейса': { api: 'GET https://{vm}/setup', min: 400, max: 900, out: () => 'HTTP/1.1 200 OK · мастер первоначальной настройки доступен' },
  'Создать снапшот перед обновлением': { api: 'POST /nodes/{node}/qemu/{vmid}/snapshot', min: 800, max: 1500, out: () => 'snapshot "pre-upgrade" создан' },
  'Загрузить новый дистрибутив': { api: 'scp', min: 700, max: 1200, out: () => 'pam-24.4.0.tar.gz  100%  412MB' },
  'Выполнить обновление': { api: 'ssh: pam-upgrade', min: 1400, max: 2600, out: () => 'Обновление 24.3.0 → 24.4.0\nМиграция схемы БД: 12 шагов, ok\nКонфигурация сохранена' },
  'Перезапустить службу': { api: 'ssh: systemctl restart pam', min: 500, max: 1000, out: () => 'active (running); версия 24.4.0' }
};

const FALLBACK = { api: 'ssh', min: 500, max: 1100, out: () => 'ok' };

async function perform(title, ctx = {}) {
  const op = OPS[title] || FALLBACK;
  const ms = rnd(op.min, op.max);
  await sleep(ms);
  const output = op.out(ctx.vmName || 'vm');
  return { ok: true, ms, output: `${op.api}\n${output}`, simulated: true };
}

module.exports = {
  mode: 'simulation',
  perform,
  /** Список операций — используется тестом, чтобы проверить покрытие сценариев. */
  operations: Object.keys(OPS)
};
