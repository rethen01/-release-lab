/** REST API прототипа. Никакого фреймворка: маршруты — таблица «метод + шаблон». */
const store = require('./store');
const engine = require('./engine');
const hv = require('./hypervisor');
const { webSteps, params: defaultParams } = require('./seed');

const json = (res, code, obj) => { res.writeHead(code, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' }); res.end(JSON.stringify(obj)); };
const body = req => new Promise((res, rej) => {
  let b = '';
  req.on('data', c => { b += c; if (b.length > 4e6) req.destroy(); });
  req.on('end', () => { try { res(b ? JSON.parse(b) : {}); } catch (e) { rej(new Error('некорректный JSON')); } });
  req.on('error', rej);
});

const routes = [];
const on = (method, pattern, fn) => {
  const keys = [];
  const rx = new RegExp('^' + pattern.replace(/:[a-zA-Z]+/g, m => { keys.push(m.slice(1)); return '([^/]+)'; }) + '$');
  routes.push({ method, rx, keys, fn });
};

// ── обзор ────────────────────────────────────────────────────────────────────
on('GET', '/api/bootstrap', async (req, res, p, q) => {
  json(res, 200, {
    workspaces: store.list('workspaces'),
    stands: store.list('stands'),
    scenarios: store.list('scenarios'),
    runs: store.list('runs').sort((a, b) => (b.startedAt || '').localeCompare(a.startedAt || '')).slice(0, 40),
    integrations: store.list('integrations'),
    logs: store.logs({}, 120),
    hypervisor: hv.mode,
    running: engine.running()
  });
});

// ── пространства ─────────────────────────────────────────────────────────────
on('GET', '/api/workspaces', async (req, res) => json(res, 200, store.list('workspaces')));
on('POST', '/api/workspaces', async (req, res) => {
  const b = await body(req);
  if (!b.name) return json(res, 400, { error: 'нужно название' });
  const ws = store.insert('workspaces', { name: b.name, kind: b.kind || 'lab', shared: b.kind === 'acceptance', members: [{ name: 'ivk', role: 'owner' }], release: b.release || '' });
  store.log({ text: `Создано пространство «${ws.name}»`, workspaceId: ws.id });
  json(res, 201, ws);
});
on('PATCH', '/api/workspaces/:id', async (req, res, p) => {
  const b = await body(req);
  const ws = store.update('workspaces', p.id, b);
  if (!ws) return json(res, 404, { error: 'не найдено' });
  json(res, 200, ws);
});

// ── стенды ───────────────────────────────────────────────────────────────────
on('GET', '/api/stands', async (req, res, p, q) => json(res, 200, store.list('stands', q.workspaceId ? { workspaceId: q.workspaceId } : {})));
on('GET', '/api/stands/:id', async (req, res, p) => {
  const s = store.get('stands', p.id);
  if (!s) return json(res, 404, { error: 'стенд не найден' });
  json(res, 200, { ...s, runs: store.list('runs', { standId: p.id }).sort((a, b) => (b.startedAt || '').localeCompare(a.startedAt || '')) });
});
on('POST', '/api/stands', async (req, res) => {
  const b = await body(req);
  if (!b.name || !b.workspaceId) return json(res, 400, { error: 'нужны название и пространство' });
  const count = Math.max(1, Math.min(6, Number(b.vmCount) || 1));
  const vms = [];
  for (let i = 0; i < count; i++) {
    const role = count > 1 && i === 0 ? 'mgmt' : 'collector';
    const name = role === 'mgmt' ? `${b.name}-mgmt` : `${b.name}-c${i}`;
    vms.push({
      id: store.uid('vm'), name, role, ip: `10.40.${Math.floor(Math.random() * 200)}.${20 + i}`,
      os: 'Debian 12', status: 'created', cpu: 4, ram: 8192, disk: 60,
      product: role === 'mgmt' ? 'PAM Server' : 'PAM Collector', version: b.version || '24.4.0',
      config: { hostname: name, domainController: '', domain: '', region: 'msk', managementServer: '', tls: false, configured: false }
    });
  }
  const stand = store.insert('stands', {
    workspaceId: b.workspaceId, name: b.name, product: 'PAM', version: b.version || '24.4.0',
    status: 'created', host: b.host || 'pve-01.lab.local', iso: b.iso || 'pam-24.4.0-x86_64.iso',
    vms, links: count > 1 ? vms.slice(1).map(v => ({ from: v.id, to: vms[0].id, label: 'управление' })) : [],
    note: b.note || ''
  });
  store.log({ text: `Создан стенд «${stand.name}» (${vms.length} ВМ)`, workspaceId: b.workspaceId, standId: stand.id });
  json(res, 201, stand);
});
on('DELETE', '/api/stands/:id', async (req, res, p) => {
  const ok = store.remove('stands', p.id);
  store.log({ text: 'Стенд удалён', standId: p.id, level: 'warn' });
  json(res, ok ? 200 : 404, { ok });
});
on('POST', '/api/stands/:id/vms/:vmId/power', async (req, res, p) => {
  const b = await body(req);
  const stand = store.get('stands', p.id);
  if (!stand) return json(res, 404, { error: 'стенд не найден' });
  const vm = stand.vms.find(v => v.id === p.vmId);
  if (!vm) return json(res, 404, { error: 'ВМ не найдена' });
  vm.status = b.action === 'stop' ? 'stopped' : 'running';
  store.update('stands', stand.id, { vms: stand.vms });
  store.log({ text: `ВМ ${vm.name}: ${b.action === 'stop' ? 'остановлена' : 'запущена'}`, standId: stand.id, source: 'stand' });
  json(res, 200, vm);
});

// ── сценарии ─────────────────────────────────────────────────────────────────
on('GET', '/api/scenarios', async (req, res, p, q) => json(res, 200, store.list('scenarios', q.workspaceId ? { workspaceId: q.workspaceId } : {})));
on('GET', '/api/scenarios/:id', async (req, res, p) => {
  const s = store.get('scenarios', p.id);
  return s ? json(res, 200, s) : json(res, 404, { error: 'сценарий не найден' });
});
on('POST', '/api/scenarios', async (req, res) => {
  const b = await body(req);
  if (!b.name || !b.workspaceId) return json(res, 400, { error: 'нужны название и пространство' });
  const sc = store.insert('scenarios', {
    workspaceId: b.workspaceId, name: b.name, product: 'PAM', version: b.version || '24.4.0',
    description: b.description || 'Записано рекордером',
    params: b.params || defaultParams,
    stages: b.stages || [{ id: 'st_conf', type: 'config', name: 'Первоначальная настройка', steps: b.steps || [] }]
  });
  store.log({ text: `Сохранён сценарий «${sc.name}»`, workspaceId: b.workspaceId });
  json(res, 201, sc);
});
on('PATCH', '/api/scenarios/:id', async (req, res, p) => {
  const b = await body(req);
  const sc = store.update('scenarios', p.id, b);
  if (!sc) return json(res, 404, { error: 'не найдено' });
  store.log({ text: `Сценарий «${sc.name}» обновлён` });
  json(res, 200, sc);
});
on('DELETE', '/api/scenarios/:id', async (req, res, p) => json(res, 200, { ok: store.remove('scenarios', p.id) }));

// ── выполнения ───────────────────────────────────────────────────────────────
on('GET', '/api/runs', async (req, res, p, q) => {
  let rows = store.list('runs', q.workspaceId ? { workspaceId: q.workspaceId } : {});
  if (q.standId) rows = rows.filter(r => r.standId === q.standId);
  json(res, 200, rows.sort((a, b) => (b.startedAt || '').localeCompare(a.startedAt || '')));
});
on('GET', '/api/runs/:id', async (req, res, p) => {
  const r = store.get('runs', p.id);
  return r ? json(res, 200, r) : json(res, 404, { error: 'выполнение не найдено' });
});
on('POST', '/api/runs', async (req, res) => {
  const b = await body(req);
  try {
    const run = engine.start(b);
    json(res, 201, run);
  } catch (e) { json(res, 400, { error: String(e.message || e) }); }
});
on('POST', '/api/runs/:id/cancel', async (req, res, p) => json(res, 200, { ok: engine.cancel(p.id) }));

// ── журнал и интеграции ──────────────────────────────────────────────────────
on('GET', '/api/logs', async (req, res, p, q) => {
  const filter = {};
  ['workspaceId', 'standId', 'runId', 'source', 'level'].forEach(k => { if (q[k]) filter[k] = q[k]; });
  json(res, 200, store.logs(filter, Number(q.limit) || 200));
});
on('GET', '/api/integrations', async (req, res, p, q) => json(res, 200, store.list('integrations', q.workspaceId ? { workspaceId: q.workspaceId } : {})));
on('PATCH', '/api/integrations/:id', async (req, res, p) => {
  const b = await body(req);
  const it = store.update('integrations', p.id, b);
  if (!it) return json(res, 404, { error: 'не найдено' });
  json(res, 200, it);
});
on('POST', '/api/integrations/:id/test', async (req, res, p) => {
  const it = store.get('integrations', p.id);
  if (!it) return json(res, 404, { error: 'не найдено' });
  await new Promise(r => setTimeout(r, 500));
  const ok = Boolean(it.url);
  const next = store.update('integrations', p.id, { status: ok ? 'connected' : 'error', checkedAt: new Date().toISOString() });
  store.log({ level: ok ? 'info' : 'warn', text: `Проверка «${it.name}»: ${ok ? 'соединение установлено (симуляция)' : 'адрес не задан'}`, workspaceId: it.workspaceId });
  json(res, 200, { ok, integration: next });
});

// ── конфигурация ВМ (её пишет страница продукта) ─────────────────────────────
function findVm(vmId) {
  const stand = store.find('stands', s => s.vms.some(v => v.id === vmId));
  if (!stand) return null;
  return { stand, vm: stand.vms.find(v => v.id === vmId) };
}
on('GET', '/api/vm/:vmId/config', async (req, res, p) => {
  const f = findVm(p.vmId);
  return f ? json(res, 200, f.vm.config) : json(res, 404, { error: 'ВМ не найдена' });
});
on('POST', '/api/vm/:vmId/config', async (req, res, p) => {
  const b = await body(req);
  const f = findVm(p.vmId);
  if (!f) return json(res, 404, { error: 'ВМ не найдена' });
  f.vm.config = { ...f.vm.config, ...b, configured: true };
  f.vm.status = 'running';
  store.update('stands', f.stand.id, { vms: f.stand.vms });
  store.log({ source: 'stand', standId: f.stand.id, text: `ВМ ${f.vm.name}: настройки сохранены (${f.vm.config.hostname})` });
  json(res, 200, f.vm.config);
});

async function handle(req, res, url) {
  const path = url.pathname.replace(/\/+$/, '') || '/';
  for (const r of routes) {
    if (r.method !== req.method) continue;
    const m = path.match(r.rx);
    if (!m) continue;
    const params = {};
    r.keys.forEach((k, i) => { params[k] = decodeURIComponent(m[i + 1]); });
    const q = Object.fromEntries(url.searchParams.entries());
    try { await r.fn(req, res, params, q); }
    catch (e) { json(res, 500, { error: String(e.message || e) }); }
    return true;
  }
  return false;
}

module.exports = { handle, json, body, findVm };
