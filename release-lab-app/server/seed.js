/**
 * Демонстрационные данные: два пространства, стенды из нескольких ВМ,
 * сценарии с этапами, история выполнений и интеграции.
 * Значения вымышленные, но структура — та, что согласована в HANDOFF.
 */
const store = require('./store');

const iso = 'pam-24.4.0-x86_64.iso';

function vm(name, role, ip, extra = {}) {
  return {
    id: store.uid('vm'), name, role, ip,
    os: 'Debian 12', status: 'running', cpu: 4, ram: 8192, disk: 60,
    product: role === 'mgmt' ? 'PAM Server' : 'PAM Collector',
    version: '24.4.0',
    config: { hostname: name, domainController: '', domain: '', region: 'msk', managementServer: '', tls: false, configured: false },
    ...extra
  };
}

/** Шаги веб-настройки: тот же формат, что пишет рекордер. */
function webSteps(withParams = true) {
  const t = v => ({ strategy: 'testid', value: v });
  return [
    { type: 'fill', locator: t('hostname'), title: 'Заполнить «Имя узла (Hostname)»', ...(withParams ? { param: 'hostname' } : { value: 'collector-01' }) },
    { type: 'fill', locator: t('domain-controller'), title: 'Заполнить «IP контроллера домена»', ...(withParams ? { param: 'domain_controller' } : { value: '10.20.1.10' }) },
    { type: 'fill', locator: t('domain-name'), title: 'Заполнить «Домен»', value: 'lab.example.local' },
    { type: 'fill', locator: t('management-server'), title: 'Заполнить «Сервер управления»', ...(withParams ? { param: 'management_server' } : { value: '10.20.1.20' }) },
    { type: 'check', locator: t('use-tls'), title: 'Отметить «Использовать TLS»' },
    { type: 'click', locator: t('save'), title: 'Нажать «Сохранить настройки»' }
  ];
}

const params = [
  { key: 'hostname', label: 'Имя узла', example: 'collector-01', secret: false },
  { key: 'domain_controller', label: 'IP контроллера домена', example: '10.20.1.10', secret: false },
  { key: 'management_server', label: 'Сервер управления', example: '10.20.1.20', secret: false },
  { key: 'admin_password', label: 'Пароль администратора', example: '', secret: true }
];

function stage(id, type, name, steps) { return { id, type, name, steps: steps || [] }; }

function seed() {
  const lab = store.insert('workspaces', { id: 'ws_lab', name: 'Лаборатория', kind: 'lab', shared: false, members: [{ name: 'ivk', role: 'owner' }] });
  const acc = store.insert('workspaces', { id: 'ws_acc', name: 'Приёмка 24.4', kind: 'acceptance', shared: true, release: '24.4.0', members: [{ name: 'ivk', role: 'owner' }, { name: 'a.petrov', role: 'editor' }, { name: 'm.sidorova', role: 'editor' }] });

  const mgmt = vm('pam-mgmt-01', 'mgmt', '10.20.1.20', { config: { hostname: 'pam-mgmt-01', domainController: '10.20.1.10', domain: 'lab.example.local', region: 'msk', managementServer: '', tls: true, configured: true } });
  const c1 = vm('collector-01', 'collector', '10.20.1.21', { config: { hostname: 'collector-01', domainController: '10.20.1.10', domain: 'lab.example.local', region: 'msk', managementServer: '10.20.1.20', tls: true, configured: true } });
  const c2 = vm('collector-02', 'collector', '10.20.1.22');

  const s1 = store.insert('stands', {
    workspaceId: lab.id, name: 'lab-pam-full', product: 'PAM', version: '24.4.0', status: 'ready',
    host: 'pve-01.lab.local', iso, vms: [mgmt, c1, c2],
    links: [{ from: c1.id, to: mgmt.id, label: 'управление' }, { from: c2.id, to: mgmt.id, label: 'управление' }],
    note: 'Полный контур: сервер управления и два коллектора'
  });
  const solo = vm('collector-solo', 'collector', '10.20.2.31');
  const s2 = store.insert('stands', {
    workspaceId: lab.id, name: 'lab-collector-solo', product: 'PAM', version: '24.4.0', status: 'ready',
    host: 'pve-02.lab.local', iso, vms: [solo], links: [], note: 'Один коллектор для проверки записи сценариев'
  });

  const a1 = vm('acc-mgmt', 'mgmt', '10.30.1.20', { config: { hostname: 'acc-mgmt', domainController: '10.30.1.10', domain: 'accept.local', region: 'spb', managementServer: '', tls: true, configured: true } });
  const a2 = vm('acc-collector-01', 'collector', '10.30.1.21', { config: { hostname: 'acc-collector-01', domainController: '10.30.1.10', domain: 'accept.local', region: 'spb', managementServer: '10.30.1.20', tls: true, configured: true } });
  const a3 = vm('acc-collector-02', 'collector', '10.30.1.22', { status: 'error' });
  const s3 = store.insert('stands', {
    workspaceId: acc.id, name: 'acc-clean-24.4', product: 'PAM', version: '24.4.0', status: 'error',
    host: 'pve-acc.lab.local', iso, vms: [a1, a2, a3],
    links: [{ from: a2.id, to: a1.id, label: 'управление' }, { from: a3.id, to: a1.id, label: 'управление' }],
    note: 'Чистая установка релиза 24.4.0'
  });
  const u1 = vm('acc-up-mgmt', 'mgmt', '10.30.2.20', { version: '24.3.0', config: { hostname: 'acc-up-mgmt', domainController: '10.30.2.10', domain: 'accept.local', region: 'nsk', managementServer: '', tls: true, configured: true } });
  const u2 = vm('acc-up-collector', 'collector', '10.30.2.21', { version: '24.3.0', config: { hostname: 'acc-up-collector', domainController: '10.30.2.10', domain: 'accept.local', region: 'nsk', managementServer: '10.30.2.20', tls: true, configured: true } });
  const s4 = store.insert('stands', {
    workspaceId: acc.id, name: 'acc-upgrade-24.3', product: 'PAM', version: '24.3.0', status: 'ready',
    host: 'pve-acc.lab.local', iso: 'pam-24.3.0-x86_64.iso', vms: [u1, u2],
    links: [{ from: u2.id, to: u1.id, label: 'управление' }], note: 'Обновление с предыдущей версии'
  });

  const scClean = store.insert('scenarios', {
    workspaceId: lab.id, name: 'Чистая установка PAM', product: 'PAM', version: '24.4.0',
    description: 'Установка ОС, установка продукта, первоначальная настройка через веб-интерфейс',
    params,
    stages: [
      stage('st_os', 'os', 'Установка ОС', [
        { type: 'hv', title: 'Создать ВМ на гипервизоре' },
        { type: 'hv', title: 'Подключить ISO и загрузиться' },
        { type: 'hv', title: 'Подтвердить установку в консоли' },
        { type: 'hv', title: 'Настроить сеть по DHCP' },
        { type: 'hv', title: 'Дождаться первой загрузки' }
      ]),
      stage('st_prod', 'product', 'Установка продукта', [
        { type: 'hv', title: 'Скопировать дистрибутив на ВМ' },
        { type: 'hv', title: 'Установить пакет продукта' },
        { type: 'hv', title: 'Запустить службу' },
        { type: 'hv', title: 'Проверить доступность веб-интерфейса' }
      ]),
      stage('st_conf', 'config', 'Первоначальная настройка', webSteps(true))
    ]
  });

  const scCollect = store.insert('scenarios', {
    workspaceId: lab.id, name: 'Первичная настройка коллектора', product: 'PAM', version: '24.4.0',
    description: 'Только веб-настройка: записано рекордером, значения вынесены в параметры',
    params, stages: [stage('st_conf', 'config', 'Первоначальная настройка', webSteps(true))]
  });

  const scUpgrade = store.insert('scenarios', {
    workspaceId: acc.id, name: 'Обновление с предыдущей версии', product: 'PAM', version: '24.4.0',
    description: 'Обновление продукта и проверка веб-интерфейса после обновления',
    params,
    stages: [
      stage('st_up', 'product', 'Обновление продукта', [
        { type: 'hv', title: 'Создать снапшот перед обновлением' },
        { type: 'hv', title: 'Загрузить новый дистрибутив' },
        { type: 'hv', title: 'Выполнить обновление' },
        { type: 'hv', title: 'Перезапустить службу' }
      ]),
      stage('st_conf', 'config', 'Проверка настройки', webSteps(true))
    ]
  });

  const ago = m => new Date(Date.now() - m * 60000).toISOString();
  store.insert('runs', {
    workspaceId: lab.id, standId: s1.id, scenarioId: scClean.id, scenarioName: scClean.name,
    status: 'ok', startedAt: ago(182), finishedAt: ago(174), trigger: 'ivk',
    values: { hostname: 'collector-01', domain_controller: '10.20.1.10', management_server: '10.20.1.20' },
    stages: [
      { id: 'st_os', name: 'Установка ОС', status: 'ok', startedAt: ago(182), finishedAt: ago(179), steps: [{ title: 'Создать ВМ на гипервизоре', status: 'ok', ms: 4200 }, { title: 'Подключить ISO и загрузиться', status: 'ok', ms: 8100 }, { title: 'Подтвердить установку в консоли', status: 'ok', ms: 1500 }, { title: 'Настроить сеть по DHCP', status: 'ok', ms: 2600 }, { title: 'Дождаться первой загрузки', status: 'ok', ms: 31000 }] },
      { id: 'st_prod', name: 'Установка продукта', status: 'ok', startedAt: ago(179), finishedAt: ago(176), steps: [{ title: 'Скопировать дистрибутив на ВМ', status: 'ok', ms: 12000 }, { title: 'Установить пакет продукта', status: 'ok', ms: 44000 }, { title: 'Запустить службу', status: 'ok', ms: 3000 }, { title: 'Проверить доступность веб-интерфейса', status: 'ok', ms: 2100 }] },
      { id: 'st_conf', name: 'Первоначальная настройка', status: 'ok', startedAt: ago(176), finishedAt: ago(174), steps: webSteps(true).map(s => ({ title: s.title, status: 'ok', ms: 400 })) }
    ]
  });

  store.insert('runs', {
    workspaceId: acc.id, standId: s3.id, scenarioId: scClean.id, scenarioName: scClean.name,
    status: 'error', startedAt: ago(46), finishedAt: ago(41), trigger: 'a.petrov',
    values: { hostname: 'acc-collector-02', domain_controller: '10.30.1.10', management_server: '10.30.1.20' },
    stages: [
      { id: 'st_os', name: 'Установка ОС', status: 'ok', startedAt: ago(46), finishedAt: ago(44), steps: [{ title: 'Создать ВМ на гипервизоре', status: 'ok', ms: 5100 }, { title: 'Подключить ISO и загрузиться', status: 'ok', ms: 9000 }, { title: 'Подтвердить установку в консоли', status: 'ok', ms: 1400 }, { title: 'Настроить сеть по DHCP', status: 'ok', ms: 2800 }, { title: 'Дождаться первой загрузки', status: 'ok', ms: 29000 }] },
      { id: 'st_prod', name: 'Установка продукта', status: 'ok', startedAt: ago(44), finishedAt: ago(42), steps: [{ title: 'Скопировать дистрибутив на ВМ', status: 'ok', ms: 11000 }, { title: 'Установить пакет продукта', status: 'ok', ms: 40000 }, { title: 'Запустить службу', status: 'ok', ms: 2800 }, { title: 'Проверить доступность веб-интерфейса', status: 'ok', ms: 2400 }] },
      { id: 'st_conf', name: 'Первоначальная настройка', status: 'error', startedAt: ago(42), finishedAt: ago(41), steps: [
        { title: 'Заполнить «Имя узла (Hostname)»', status: 'ok', ms: 320 },
        { title: 'Заполнить «IP контроллера домена»', status: 'ok', ms: 280 },
        { title: 'Заполнить «Домен»', status: 'ok', ms: 260 },
        { title: 'Заполнить «Сервер управления»', status: 'error', ms: 8000, error: 'Таймаут: элемент management-server не появился за 8000 мс', output: 'locator(waitFor) → timeout 8000ms\n  waiting for getByTestId(\'management-server\')\n  page: https://acc-collector-02.lab.local/setup' },
        { title: 'Отметить «Использовать TLS»', status: 'skipped' },
        { title: 'Нажать «Сохранить настройки»', status: 'skipped' }
      ] }
    ]
  });

  store.insert('integrations', { workspaceId: lab.id, kind: 'proxmox', name: 'Proxmox VE · лаборатория', url: 'https://pve-01.lab.local:8006', node: 'pve-01', status: 'connected', mode: 'simulation', note: 'Прототип работает в режиме симуляции: реальные ВМ не создаются' });
  store.insert('integrations', { workspaceId: lab.id, kind: 'grafana', name: 'Grafana · логи стендов', url: '', status: 'disabled', mode: 'simulation', note: 'Не подключена. Из карточки стенда будет открываться дашборд с фильтром по стенду' });
  store.insert('integrations', { workspaceId: acc.id, kind: 'proxmox', name: 'Proxmox VE · приёмка', url: 'https://pve-acc.lab.local:8006', node: 'pve-acc', status: 'connected', mode: 'simulation' });
  store.insert('integrations', { workspaceId: acc.id, kind: 'grafana', name: 'Grafana · приёмка', url: 'https://grafana.lab.local/d/stands', status: 'connected', mode: 'simulation' });

  store.log({ level: 'info', source: 'platform', text: 'Пространства и демонстрационные стенды созданы' });
  store.log({ level: 'error', source: 'run', workspaceId: acc.id, standId: s3.id, text: 'Первоначальная настройка: таймаут на шаге «Сервер управления»' });

  return { workspaces: [lab.id, acc.id], stands: [s1.id, s2.id, s3.id, s4.id], scenarios: [scClean.id, scCollect.id, scUpgrade.id] };
}

module.exports = { seed, webSteps, params };
