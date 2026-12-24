/* Ядро интерфейса: состояние, доступ к API, живые обновления, роутер, общие элементы. */
window.RL = (function () {
  const state = {
    data: { workspaces: [], stands: [], scenarios: [], runs: [], integrations: [], logs: [] },
    wsId: null, view: 'stands', params: {}, theme: 'dark', transport: null, ready: false,
    csrf: null, user: null
  };
  const views = {};
  const $ = s => document.querySelector(s);
  const esc = s => String(s == null ? '' : s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  // ── разметка ──
  function el(tag, attrs = {}, kids = []) {
    const n = document.createElement(tag);
    Object.entries(attrs).forEach(([k, v]) => {
      if (v == null || v === false) return;
      if (k === 'class') n.className = v;
      else if (k === 'text') n.textContent = v;
      else if (k === 'html') n.innerHTML = v;
      else if (k.startsWith('on')) n.addEventListener(k.slice(2), v);
      else n.setAttribute(k, v === true ? '' : v);
    });
    (Array.isArray(kids) ? kids : [kids]).forEach(k => { if (k == null) return; n.appendChild(typeof k === 'string' ? document.createTextNode(k) : k); });
    return n;
  }

  // ── форматирование ──
  const fmtTime = iso => iso ? new Date(iso).toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit', second: '2-digit' }) : '—';
  const fmtDate = iso => iso ? new Date(iso).toLocaleString('ru-RU', { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' }) : '—';
  function fmtDur(a, b) {
    if (!a) return '—';
    const ms = (b ? new Date(b) : new Date()) - new Date(a);
    if (ms < 1000) return ms + ' мс';
    const s = Math.round(ms / 1000);
    return s < 60 ? s + ' с' : Math.floor(s / 60) + ' мин ' + (s % 60) + ' с';
  }
  const fmtMs = ms => ms == null ? '' : ms < 1000 ? ms + ' мс' : (ms / 1000).toFixed(1) + ' с';
  const STATUS = { ok: ['ok', 'готово'], error: ['err', 'ошибка'], running: ['run', 'выполняется'], pending: ['', 'ожидает'], skipped: ['', 'пропущен'], cancelled: ['warn', 'отменено'], ready: ['ok', 'готов'], created: ['', 'создан'], stopped: ['', 'остановлена'], connected: ['ok', 'подключено'], disabled: ['', 'выключено'] };
  function pill(status, label) {
    const [cls, def] = STATUS[status] || ['', status];
    return `<span class="pill ${cls}"><span class="dot"></span>${esc(label || def)}</span>`;
  }

  // ── API ──
  async function req(method, path, body) {
    const headers = {};
    if (body) headers['content-type'] = 'application/json';
    if (state.csrf && method !== 'GET') headers['x-csrf-token'] = state.csrf;
    const r = await fetch('api/' + path.replace(/^\//, ''), {
      method, headers,
      body: body ? JSON.stringify(body) : undefined
    });
    const data = await r.json().catch(() => ({}));
    if (r.status === 401 && api.loginRequired) api.loginRequired();
    if (!r.ok) throw new Error(data.error || 'ошибка запроса ' + r.status);
    return data;
  }
  const api = {
    loginRequired: null,
    get: p => req('GET', p),
    post: (p, b) => req('POST', p, b || {}),
    patch: (p, b) => req('PATCH', p, b),
    del: p => req('DELETE', p)
  };

  // ── уведомления ──
  function toast(text, kind = '') {
    const t = el('div', { class: 'toast ' + kind, text });
    $('#toasts').appendChild(t);
    setTimeout(() => { t.style.opacity = '0'; setTimeout(() => t.remove(), 250); }, 3600);
  }

  // ── модальное окно ──
  let modalOk = null;
  function modal({ title, sub = '', body = '', okText = 'Готово', onOk }) {
    $('#mTitle').textContent = title;
    $('#mSub').textContent = sub;
    $('#mBody').innerHTML = body;
    $('#mOk').textContent = okText;
    modalOk = onOk;
    $('#modal').classList.remove('hidden');
    const first = $('#mBody').querySelector('input,select,textarea');
    if (first) setTimeout(() => first.focus(), 30);
    return $('#mBody');
  }
  function closeModal() { $('#modal').classList.add('hidden'); modalOk = null; }
  $('#mCancel').addEventListener('click', closeModal);
  $('#modal').addEventListener('click', e => { if (e.target.id === 'modal') closeModal(); });
  $('#mOk').addEventListener('click', async () => {
    if (!modalOk) return closeModal();
    try { const keep = await modalOk($('#mBody')); if (!keep) closeModal(); }
    catch (e) { toast(e.message, 'err'); }
  });

  // ── данные ──
  let refreshTimer = null;
  async function refresh(rerender = true) {
    const d = await api.get('bootstrap');
    state.data = d;
    if (!state.wsId || !d.workspaces.some(w => w.id === state.wsId)) state.wsId = (d.workspaces[0] || {}).id;
    state.ready = true;
    paintChrome();
    if (rerender && !['recorder', 'settings', 'integrations'].includes(state.view)) render();
  }
  function scheduleRefresh() {
    if (refreshTimer) return;
    refreshTimer = setTimeout(() => { refreshTimer = null; refresh().catch(() => {}); }, 250);
  }

  const inWs = rows => rows.filter(r => r.workspaceId === state.wsId);
  const ws = () => state.data.workspaces.find(w => w.id === state.wsId) || {};
  const stands = () => inWs(state.data.stands);
  const scenarios = () => inWs(state.data.scenarios);
  const runs = () => inWs(state.data.runs);
  const integrations = () => inWs(state.data.integrations);
  const standById = id => state.data.stands.find(s => s.id === id);
  const scenarioById = id => state.data.scenarios.find(s => s.id === id);
  const runById = id => state.data.runs.find(r => r.id === id);

  // ── роутер и отрисовка ──
  function go(view, params = {}) {
    state.view = view; state.params = params;
    document.querySelectorAll('.nav a').forEach(a => a.classList.toggle('on', a.dataset.view === view || (view === 'stand' && a.dataset.view === 'stands') || (view === 'run' && a.dataset.view === 'runs') || (view === 'scenario' && a.dataset.view === 'scenarios')));
    render();
    window.scrollTo({ top: 0 });
  }
  function render() {
    const v = views[state.view];
    const root = $('#view');
    if (!v) { root.innerHTML = '<div class="empty">Раздел не найден</div>'; return; }
    if (v.leave) v.leave();
    root.innerHTML = v.html(state);
    if (v.mount) v.mount(root, state);
  }

  function paintChrome() {
    const sw = $('#wsSwitch');
    sw.innerHTML = '';
    state.data.workspaces.forEach(w => {
      const b = el('button', { class: w.id === state.wsId ? 'on' : '', text: w.kind === 'lab' ? 'Лаборатория' : 'Приёмка', onclick: () => { state.wsId = w.id; go(state.view === 'stand' || state.view === 'run' || state.view === 'scenario' ? (w.kind === 'lab' ? 'stands' : 'stands') : state.view); } });
      sw.appendChild(b);
    });
    const w = ws();
    $('#wsMeta').textContent = w.name ? `${w.name}${w.release ? ' · релиз ' + w.release : ''}${w.shared ? ' · доступ у ' + w.members.length + ' чел.' : ' · личное'}` : '';
    const errCount = runs().filter(r => r.status === 'error').length;
    const runsLink = document.querySelector('.nav a[data-view="runs"]');
    runsLink.innerHTML = 'Выполнения' + (errCount ? `<span class="badge">${errCount}</span>` : '');
  }

  // ── живые обновления: WebSocket, при недоступности — SSE ──
  function connect() {
    const base = location.pathname.replace(/[^/]*$/, '');
    let ws;
    try { ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + base + 'ws'); }
    catch (e) { return connectSSE(); }
    const timer = setTimeout(() => { try { ws.close(); } catch {} connectSSE(); }, 4000);
    ws.onopen = () => { clearTimeout(timer); state.transport = 'ws'; $('#connChip').textContent = 'обновления: WebSocket'; };
    ws.onmessage = ev => onEvent(JSON.parse(ev.data));
    ws.onerror = () => { clearTimeout(timer); connectSSE(); };
    ws.onclose = () => { if (state.transport === 'ws') { state.transport = null; $('#connChip').textContent = 'соединение потеряно, переподключаю…'; setTimeout(connect, 2000); } };
  }
  function connectSSE() {
    if (state.transport === 'sse') return;
    const es = new EventSource('events');
    es.onopen = () => { state.transport = 'sse'; $('#connChip').textContent = 'обновления: SSE'; };
    es.onmessage = ev => onEvent(JSON.parse(ev.data));
    es.onerror = () => { $('#connChip').textContent = 'нет связи с сервером'; };
  }
  function onEvent(m) {
    if (m.t === 'change' || m.t === 'log') scheduleRefresh();
    if (m.t === 'log' && views.logs && state.view === 'logs') views.logs.append(m.entry);
    if (m.t === 'change' && m.collection === 'runs' && state.view === 'recorder' && views.recorder.onRunChange) views.recorder.onRunChange(m);
  }

  // ── тема ──
  $('#themeBtn').addEventListener('click', () => {
    state.theme = state.theme === 'dark' ? 'light' : 'dark';
    document.documentElement.dataset.theme = state.theme;
    $('#themeName').textContent = state.theme === 'dark' ? 'тёмная' : 'светлая';
    try { localStorage.setItem('rl_theme', state.theme); } catch {}
  });
  try { const t = localStorage.getItem('rl_theme'); if (t) { state.theme = t; document.documentElement.dataset.theme = t; $('#themeName').textContent = t === 'dark' ? 'тёмная' : 'светлая'; } } catch {}

  document.querySelectorAll('.nav a').forEach(a => a.addEventListener('click', () => go(a.dataset.view)));

  return { state, views, api, el, esc, toast, modal, closeModal, refresh, go, render, connect, pill, fmtTime, fmtDate, fmtDur, fmtMs, ws, stands, scenarios, runs, integrations, standById, scenarioById, runById, inWs, $ };
})();
