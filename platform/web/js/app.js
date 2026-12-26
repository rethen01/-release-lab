/* Release Lab — новый UI: три экрана (стенды, сценарии, история) + фокус-рекордер.
   Бэкенд и API без изменений; классический UI доступен через шестерёнку. */
(() => {
  'use strict';

  const S = {
    data: null, screen: 'stands', wsFilter: 'all',
    user: null, csrf: null, theme: 'dark',
    expanded: new Set(), scenarioOpen: null, runOpen: null,
  };
  const $ = s => document.querySelector(s);
  const esc = s => String(s == null ? '' : s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  function el(tag, attrs = {}, kids = []) {
    const n = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (v == null || v === false) continue;
      if (k === 'class') n.className = v;
      else if (k === 'text') n.textContent = v;
      else if (k === 'html') n.innerHTML = v;
      else if (k.startsWith('on')) n.addEventListener(k.slice(2), v);
      else n.setAttribute(k, v === true ? '' : v);
    }
    for (const k of Array.isArray(kids) ? kids : [kids]) {
      if (k == null) continue;
      n.appendChild(typeof k === 'string' ? document.createTextNode(k) : k);
    }
    return n;
  }

  // ── API ──
  async function req(method, path, body) {
    const headers = {};
    if (body) headers['content-type'] = 'application/json';
    if (S.csrf && method !== 'GET') headers['x-csrf-token'] = S.csrf;
    const r = await fetch('/api/' + path.replace(/^\//, ''), {
      method, headers, body: body ? JSON.stringify(body) : undefined,
    });
    const data = await r.json().catch(() => ({}));
    if (r.status === 401) showLogin('Сессия истекла — войдите снова');
    if (!r.ok) throw new Error(data.error || 'Ошибка запроса ' + r.status);
    return data;
  }
  const api = {
    get: p => req('GET', p),
    post: (p, b) => req('POST', p, b || {}),
    patch: (p, b) => req('PATCH', p, b),
    del: p => req('DELETE', p),
  };

  // ── уведомления и модальные окна ──
  function toast(text, kind = '') {
    const t = el('div', { class: 'toast ' + kind, text });
    $('#toasts').appendChild(t);
    setTimeout(() => { t.style.opacity = '0'; setTimeout(() => t.remove(), 250); }, 3600);
  }

  let modalOk = null;
  function modal({ title, sub = '', body, okText = 'Готово', onOk }) {
    $('#mTitle').textContent = title;
    $('#mSub').textContent = sub;
    const box = $('#mBody');
    box.innerHTML = '';
    if (typeof body === 'string') box.innerHTML = body; else if (body) box.appendChild(body);
    $('#mOk').textContent = okText;
    modalOk = onOk || null;
    $('#modal').classList.remove('hidden');
    const first = box.querySelector('input,select');
    if (first) setTimeout(() => first.focus(), 30);
    return box;
  }
  function closeModal() { $('#modal').classList.add('hidden'); modalOk = null; }
  $('#mCancel').addEventListener('click', closeModal);
  $('#modal').addEventListener('click', e => { if (e.target.id === 'modal') closeModal(); });
  $('#mOk').addEventListener('click', async () => {
    if (!modalOk) return closeModal();
    try { const keep = await modalOk($('#mBody')); if (!keep) closeModal(); }
    catch (e) { toast(e.message, 'err'); }
  });

  function field(label, input) {
    return el('div', { class: 'field' }, [el('label', { text: label }), input]);
  }
  function input(attrs = {}) { return el('input', attrs); }

  // ── вход ──
  function showLogin(message) {
    const box = $('#login');
    if (!box.classList.contains('hidden')) return;
    box.innerHTML = '';
    const name = input({ id: 'loginName', autocomplete: 'username' });
    const pass = input({ id: 'loginPass', type: 'password', autocomplete: 'current-password' });
    const msg = el('p', { class: 'sub', text: message || 'Войдите, чтобы продолжить' });
    const card = el('div', { class: 'card' }, [
      el('h1', { text: 'Release Lab' }), msg,
      field('Имя', name), field('Пароль', pass),
      el('button', { class: 'btn primary', text: 'Войти', onclick: doLogin }),
    ]);
    box.appendChild(card);
    box.classList.remove('hidden');
    async function doLogin() {
      try {
        const r = await api.post('auth/login', { name: name.value.trim(), password: pass.value });
        S.csrf = r.csrf; S.user = r;
        box.classList.add('hidden');
        await refresh();
        connect();
      } catch (e) { msg.textContent = e.message; }
    }
    pass.addEventListener('keydown', e => { if (e.key === 'Enter') doLogin(); });
    setTimeout(() => name.focus(), 30);
  }

  // ── данные и живые обновления ──
  let refreshTimer = null;
  async function refresh() {
    S.data = await api.get('bootstrap');
    renderTop();
    render();
  }
  function scheduleRefresh() {
    if (refreshTimer) return;
    refreshTimer = setTimeout(() => { refreshTimer = null; refresh().catch(() => {}); }, 250);
  }

  let transport = null;
  function connect() {
    let ws;
    try { ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/ws'); }
    catch (e) { return connectSSE(); }
    const timer = setTimeout(() => { try { ws.close(); } catch (e) {} connectSSE(); }, 4000);
    ws.onopen = () => { clearTimeout(timer); transport = 'ws'; connState(true); };
    ws.onmessage = ev => { const m = JSON.parse(ev.data); if (m.t === 'change' || m.t === 'log') scheduleRefresh(); };
    ws.onerror = () => { clearTimeout(timer); connectSSE(); };
    ws.onclose = () => { if (transport === 'ws') { transport = null; connState(false); setTimeout(connect, 2000); } };
  }
  function connectSSE() {
    if (transport === 'sse') return;
    const es = new EventSource('/events');
    es.onopen = () => { transport = 'sse'; connState(true); };
    es.onmessage = ev => { const m = JSON.parse(ev.data); if (m.t === 'change' || m.t === 'log') scheduleRefresh(); };
    es.onerror = () => connState(false);
  }
  function connState(ok) {
    const d = $('#conn .dot');
    d.className = 'dot ' + (ok ? 'ok' : 'error');
    $('#conn').title = ok ? 'Живые обновления подключены' : 'Нет связи с сервером';
  }

  // ── общие помощники ──
  const wsById = id => (S.data.workspaces || []).find(w => w.id === id);
  const visible = rows => S.wsFilter === 'all' ? rows : rows.filter(r => r.workspaceId === S.wsFilter);
  const allVms = () => visible(S.data.stands).flatMap(s => s.vms.map(v => ({ ...v, standName: s.name, standId: s.id, workspaceId: s.workspaceId })));
  const fmtTime = iso => iso ? new Date(iso).toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit', second: '2-digit' }) : '—';
  const fmtDate = iso => iso ? new Date(iso).toLocaleString('ru-RU', { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit' }) : '—';
  const fmtMs = ms => ms == null ? '' : ms < 1000 ? ms + ' мс' : (ms / 1000).toFixed(1) + ' с';
  const dot = status => el('span', { class: 'dot ' + (status || '') });
  const STATUS_RU = { ok: 'готово', error: 'ошибка', running: 'выполняется', pending: 'ожидает', skipped: 'пропущен', cancelled: 'отменено', ready: 'готов', created: 'создан', stopped: 'остановлена' };

  function renderTop() {
    const f = $('#wsFilter');
    f.innerHTML = '';
    const chips = [{ id: 'all', name: 'Все' }, ...S.data.workspaces.map(w => ({ id: w.id, name: w.kind === 'lab' ? 'Лаборатория' : w.name }))];
    for (const c of chips) {
      f.appendChild(el('button', {
        class: 'chip' + (S.wsFilter === c.id ? ' on' : ''), text: c.name,
        onclick: () => { S.wsFilter = c.id; renderTop(); render(); },
      }));
    }
    document.querySelectorAll('#tabs button').forEach(b => b.classList.toggle('on', b.dataset.screen === S.screen));
  }

  function go(screen) { S.screen = screen; renderTop(); render(); window.scrollTo({ top: 0 }); }
  document.querySelectorAll('#tabs button').forEach(b => b.addEventListener('click', () => go(b.dataset.screen)));

  function render() {
    const root = $('#view');
    root.innerHTML = '';
    if (!S.data) return;
    if (S.screen === 'stands') renderStands(root);
    else if (S.screen === 'scenarios') renderScenarios(root);
    else renderHistory(root);
  }

  // ── экран: стенды ──
  function renderStands(root) {
    const head = el('div', { class: 'screen-head' }, [
      el('h1', { text: 'Стенды' }),
      el('span', { class: 'sub', text: 'ВМ и их состояние' }),
      el('button', { class: 'btn', text: 'Новый стенд', onclick: newStandModal }),
    ]);
    root.appendChild(head);
    const stands = visible(S.data.stands);
    if (!stands.length) { root.appendChild(el('div', { class: 'card empty', text: 'Стендов пока нет. Создайте первый — и запишите настройку продукта.' })); return; }
    for (const s of stands) {
      const group = el('div', { class: 'stand-group' });
      group.appendChild(el('div', { class: 'stand-head' }, [
        dot(s.status),
        el('b', { text: s.name }),
        el('span', { class: 'meta mono', text: `${s.product} ${s.version} · ${s.vms.length} ВМ` }),
        s.note ? el('span', { class: 'note', text: s.note }) : null,
      ]));
      const grid = el('div', { class: 'vm-grid' });
      for (const v of s.vms) grid.appendChild(vmCard(s, v));
      group.appendChild(grid);
      root.appendChild(group);
    }
  }

  function vmCard(stand, vm) {
    const configured = vm.config && vm.config.configured;
    const card = el('div', { class: 'card vm-card' });
    card.appendChild(el('div', { class: 'vm-top' }, [
      dot(vm.status),
      el('b', { text: vm.name }),
      el('span', { class: 'role', text: vm.role === 'mgmt' ? 'сервер управления' : 'коллектор' }),
      el('span', { class: 'configured' + (configured ? '' : ' no'), text: configured ? 'настроена' : 'не настроена' }),
    ]));
    card.appendChild(el('div', { class: 'vm-actions' }, [
      el('button', { class: 'btn sm primary', text: 'Записать настройку', onclick: () => openRecorder(stand, vm) }),
      el('button', { class: 'btn sm', text: 'Применить сценарий', onclick: () => applyModal(stand, vm) }),
    ]));
    const more = el('button', { class: 'link-more', text: 'Подробнее' });
    const details = el('dl', { class: 'vm-details hidden' });
    const c = vm.config || {};
    const rows = [
      ['Адрес', vm.ip], ['ОС', vm.os], ['Ресурсы', `${vm.cpu} vCPU · ${vm.ram / 1024} ГБ · ${vm.disk} ГБ`],
      ['Hostname', c.hostname || '—'], ['Домен', c.domain || '—'], ['TLS', c.tls ? 'включён' : 'выключен'],
    ];
    for (const [k, v] of rows) details.appendChild(el('dt', { text: k })), details.appendChild(el('dd', { text: v }));
    details.appendChild(el('div', { class: 'power' }, [
      el('button', { class: 'btn sm', text: 'Запустить', onclick: () => power(stand, vm, 'start') }),
      el('button', { class: 'btn sm', text: 'Остановить', onclick: () => power(stand, vm, 'stop') }),
    ]));
    more.addEventListener('click', () => {
      const hidden = details.classList.toggle('hidden');
      more.textContent = hidden ? 'Подробнее' : 'Свернуть';
    });
    card.appendChild(more);
    card.appendChild(details);
    return card;
  }

  async function power(stand, vm, action) {
    try {
      await api.post(`stands/${stand.id}/vms/${vm.id}/power`, { action });
      toast(action === 'stop' ? 'ВМ остановлена' : 'ВМ запущена');
      refresh();
    } catch (e) { toast(e.message, 'err'); }
  }

  function newStandModal() {
    const name = input({ placeholder: 'lab-pam-01' });
    const ws = el('select', {}, S.data.workspaces.map(w => el('option', { value: w.id, text: w.name })));
    const count = input({ type: 'number', value: '2', min: '1', max: '6' });
    const note = input({ placeholder: 'необязательно' });
    modal({
      title: 'Новый стенд', sub: 'ВМ создаются в симуляции; настройка записывается настоящим браузером.',
      body: el('div', {}, [field('Название', name), field('Пространство', ws), field('Число ВМ', count), field('Заметка', note)]),
      okText: 'Создать',
      onOk: async () => {
        await api.post('stands', { name: name.value.trim(), workspaceId: ws.value, vmCount: Number(count.value) || 1, note: note.value.trim() });
        toast('Стенд создан');
        refresh();
      },
    });
  }

  function applyModal(stand, vm) {
    const scenarios = visible(S.data.scenarios);
    if (!scenarios.length) { toast('Сначала запишите сценарий на вкладке «Сценарии»', 'err'); return; }
    const sc = el('select', {}, scenarios.map(s => el('option', { value: s.id, text: s.name })));
    const paramsBox = el('div', {});
    function drawParams() {
      paramsBox.innerHTML = '';
      const scenario = scenarios.find(s => s.id === sc.value);
      for (const p of scenario.params || []) {
        const inp = input({ type: p.secret ? 'password' : 'text', value: p.secret ? '' : (p.example || ''), 'data-key': p.key });
        paramsBox.appendChild(field(p.label + (p.secret ? ' (секрет)' : ''), inp));
      }
    }
    sc.addEventListener('change', drawParams);
    drawParams();
    modal({
      title: `Применить сценарий · ${vm.name}`, sub: 'Шаги выполнятся на этой ВМ настоящим Chromium.',
      body: el('div', {}, [field('Сценарий', sc), paramsBox]),
      okText: 'Выполнить',
      onOk: async box => {
        const values = {};
        box.querySelectorAll('[data-key]').forEach(i => values[i.dataset.key] = i.value);
        await api.post('runs', { standId: stand.id, scenarioId: sc.value, vmId: vm.id, values });
        toast('Выполнение запущено');
        go('history');
        refresh();
      },
    });
  }

  // ── экран: сценарии ──
  function renderScenarios(root) {
    root.appendChild(el('div', { class: 'screen-head' }, [
      el('h1', { text: 'Сценарии' }),
      el('span', { class: 'sub', text: 'Записанные настройки продукта' }),
    ]));
    const scenarios = visible(S.data.scenarios);
    if (!scenarios.length) {
      root.appendChild(el('div', { class: 'card empty', text: 'Сценариев пока нет. Откройте ВМ на вкладке «Стенды» и нажмите «Записать настройку».' }));
      return;
    }
    const list = el('div', { class: 'sc-list' });
    for (const s of scenarios) {
      const steps = (s.stages || []).flatMap(st => st.steps || []);
      const row = el('div', { class: 'card sc-row', onclick: () => { S.scenarioOpen = S.scenarioOpen === s.id ? null : s.id; render(); } }, [
        el('div', { class: 'top-line' }, [
          el('b', { text: s.name }),
          el('span', { class: 'meta', text: `${steps.length} шагов · ${fmtDate(s.createdAt)}` }),
        ]),
        s.description ? el('div', { class: 'desc', text: s.description }) : null,
        el('div', { class: 'param-chips' }, (s.params || []).map(p => el('span', { class: p.secret ? 'secret' : '', text: p.key }))),
      ]);
      list.appendChild(row);
      if (S.scenarioOpen === s.id) list.appendChild(scenarioDetail(s));
    }
    root.appendChild(list);
  }

  function scenarioDetail(s) {
    const steps = (s.stages || []).flatMap(st => st.steps || []);
    const box = el('div', { class: 'card sc-detail' });
    box.appendChild(el('div', { class: 'head' }, [
      el('b', { text: s.name }),
      el('button', { class: 'btn sm primary', text: 'Проверить на ВМ', onclick: () => previewModal(s) }),
      el('button', { class: 'btn sm danger', text: 'Удалить', onclick: async () => { await api.del('scenarios/' + s.id); S.scenarioOpen = null; toast('Сценарий удалён'); refresh(); } }),
    ]));
    const list = el('div', { class: 'step-list' });
    steps.forEach((st, i) => {
      const val = st.param ? 'параметр: ' + st.param : (st.value != null ? st.value : '');
      list.appendChild(el('div', { class: 'step-row' }, [
        el('span', { class: 'n', text: String(i + 1).padStart(2, '0') }),
        el('span', { class: 'tag', text: st.type }),
        el('span', { text: st.title }),
        val ? el('span', { class: 'val' + (st.param ? ' param' : ''), text: st.secret ? '••••••••' : val }) : null,
      ]));
    });
    box.appendChild(list);
    return box;
  }

  function previewModal(s) {
    const vms = allVms();
    if (!vms.length) { toast('Нет доступных ВМ', 'err'); return; }
    const vmSel = el('select', {}, vms.map(v => el('option', { value: v.id, text: `${v.standName} · ${v.name}` })));
    const paramsBox = el('div', {});
    for (const p of s.params || []) {
      paramsBox.appendChild(field(p.label + (p.secret ? ' (секрет)' : ''), input({ type: p.secret ? 'password' : 'text', value: p.secret ? '' : (p.example || ''), 'data-key': p.key })));
    }
    const result = el('div', {});
    const body = el('div', {}, [field('ВМ', vmSel), paramsBox, result]);
    modal({
      title: 'Проверка сценария', sub: 'Шаги выполнятся на выбранной ВМ; сценарий не сохраняется.',
      body, okText: 'Выполнить',
      onOk: async box => {
        const values = {};
        box.querySelectorAll('[data-key]').forEach(i => values[i.dataset.key] = i.value);
        const steps = (s.stages || []).flatMap(st => st.steps || []);
        $('#mOk').disabled = true;
        $('#mOk').textContent = 'Выполняю…';
        try {
          const out = await previewViaWS(`/product/${vmSel.value}`, steps, values);
          result.innerHTML = '';
          result.appendChild(el('div', { class: 'step-list' }, out.steps.map(st => el('div', { class: 'step-row' }, [
            el('span', { class: 'tag', text: st.status }),
            el('span', { text: st.title }),
            el('span', { class: 'val', text: st.error || fmtMs(st.ms) }),
          ]))));
          toast(out.ok ? 'Все шаги выполнены успешно' : 'Проверка остановлена на ошибке', out.ok ? '' : 'err');
        } catch (e) { toast(e.message, 'err'); }
        $('#mOk').disabled = false;
        $('#mOk').textContent = 'Закрыть';
        modalOk = null;
        return true;
      },
    });
  }

  function previewViaWS(url, steps, values) {
    return new Promise((resolve, reject) => {
      const ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/recorder/ws');
      const timer = setTimeout(() => { try { ws.close(); } catch (e) {} reject(new Error('Таймаут проверки')); }, 60000);
      ws.onmessage = ev => {
        const m = JSON.parse(ev.data);
        if (m.t === 'hello') ws.send(JSON.stringify({ t: 'preview', url, steps, values }));
        if (m.t === 'preview-done') { clearTimeout(timer); ws.close(); resolve(m); }
        if (m.t === 'error') { clearTimeout(timer); ws.close(); reject(new Error(m.message)); }
      };
      ws.onerror = () => { clearTimeout(timer); reject(new Error('Нет связи с браузером стенда')); };
    });
  }

  // ── экран: история ──
  function renderHistory(root) {
    root.appendChild(el('div', { class: 'screen-head' }, [
      el('h1', { text: 'История' }),
      el('span', { class: 'sub', text: 'Выполнения и журнал' }),
    ]));
    const runs = visible(S.data.runs);
    const list = el('div', { class: 'run-list' });
    if (!runs.length) list.appendChild(el('div', { class: 'card empty', text: 'Выполнений пока не было.' }));
    for (const r of runs) {
      const row = el('div', { class: 'card run-row', onclick: () => { S.runOpen = S.runOpen === r.id ? null : r.id; render(); } }, [
        el('div', { class: 'line' }, [
          dot(r.status),
          el('b', { text: r.scenarioName || 'Сценарий' }),
          el('span', { class: 'sub', text: STATUS_RU[r.status] || r.status }),
          r.status === 'running' ? el('button', { class: 'btn sm danger', text: 'Отменить', onclick: async e => { e.stopPropagation(); await api.post(`runs/${r.id}/cancel`, {}); toast('Команда отмены отправлена'); refresh(); } }) : null,
          el('span', { class: 'when', text: fmtDate(r.startedAt) }),
        ]),
        el('div', { class: 'what', text: `${r.standName || ''} · ${r.vmName || ''} · ${r.trigger || ''}` }),
      ]);
      list.appendChild(row);
      if (S.runOpen === r.id) list.appendChild(timeline(r));
    }
    root.appendChild(list);

    const logs = (S.data.logs || []).slice(0, 50);
    const block = el('div', { class: 'logs-block' }, [el('h2', { text: 'Журнал' })]);
    const card = el('div', { class: 'card', style: 'padding: 10px 16px' });
    for (const l of logs) {
      card.appendChild(el('div', { class: 'log-row' }, [
        el('span', { class: 't', text: fmtTime(l.ts) }),
        dot(l.level === 'error' ? 'error' : l.level === 'warn' ? 'running' : 'ok'),
        el('span', { class: 'src', text: l.source }),
        el('span', { text: l.text }),
      ]));
    }
    block.appendChild(card);
    root.appendChild(block);
  }

  function timeline(r) {
    const box = el('div', { class: 'card timeline' });
    for (const st of r.stages || []) {
      const block = el('div', { class: 'stage-block' }, [
        el('div', { class: 'stage-name' }, [dot(st.status), el('span', { text: st.name })]),
      ]);
      for (const s of st.steps || []) {
        block.appendChild(el('div', { class: 't-step' }, [
          el('span', { class: 'st ' + (s.status || ''), text: STATUS_RU[s.status] || s.status || '' }),
          el('span', { text: s.title }),
          el('span', { class: 'ms', text: fmtMs(s.ms) }),
        ]));
        if (s.output) block.appendChild(el('pre', { text: s.output }));
      }
      box.appendChild(block);
    }
    return box;
  }

  // ── рекордер (фокус-режим) ──
  const paramKey = a => {
    const l = a.locator;
    if (l.strategy === 'testid') return l.value.replace(/-/g, '_');
    if (l.strategy === 'css' && String(l.value).startsWith('#')) return l.value.slice(1).replace(/-/g, '_');
    return 'param_' + (a.id || '');
  };

  function openRecorder(stand, vm, scenario) {
    const R = { actions: [], recording: false, ws: null, vw: 1280, vh: 800 };
    const root = $('#recorder');
    root.innerHTML = '';
    root.classList.remove('hidden');

    const recDot = el('span', { class: 'rec-dot' });
    const recBtn = el('button', { class: 'btn primary', text: '● Начать запись' });
    const stopBtn = el('button', { class: 'btn', text: '■ Завершить', disabled: true });
    const saveBtn = el('button', { class: 'btn primary', text: 'Сохранить', disabled: true });
    const closeBtn = el('button', { class: 'btn', text: 'Закрыть' });
    const top = el('div', { class: 'rec-top' }, [
      recDot, el('b', { text: vm.name }),
      el('span', { class: 'sub', text: stand.name + ' · запись веб-настройки' }),
      el('div', { class: 'spacer' }), recBtn, stopBtn, saveBtn, closeBtn,
    ]);

    const img = el('img', { alt: 'Экран браузера стенда', style: 'display:none' });
    const ph = el('span', { class: 'ph', text: 'Запускаю Chromium и открываю веб-интерфейс ВМ…' });
    const screen = el('div', { class: 'rec-screen', tabindex: '0' }, [ph, img]);
    const hint = el('div', { class: 'rec-hint', text: 'Кликните по экрану и работайте как обычно: мышь, клавиатура, колесо. Действия появляются справа.' });
    const view = el('div', { class: 'rec-view' }, [screen, hint]);

    const count = el('span', { class: 'count', text: '0' });
    const stepsList = el('div', { class: 'list' }, [el('div', { class: 'rec-empty', text: 'Нажмите «Начать запись» и пройдите настройку продукта.' })]);
    const stepsPane = el('div', { class: 'rec-steps' }, [
      el('div', { class: 'head' }, [el('b', { text: 'Записанные действия' }), count]),
      stepsList,
    ]);
    root.appendChild(el('div', { class: 'rec-body' }, [view, stepsPane]));
    root.insertBefore(top, root.firstChild);

    function drawSteps() {
      count.textContent = String(R.actions.length);
      saveBtn.disabled = !R.actions.length || R.recording;
      stepsList.innerHTML = '';
      if (!R.actions.length) {
        stepsList.appendChild(el('div', { class: 'rec-empty', text: R.recording ? 'Жду первое действие в странице продукта…' : 'Нажмите «Начать запись» и пройдите настройку продукта.' }));
        return;
      }
      R.actions.forEach((a, i) => {
        const row = el('div', { class: 'rec-step' }, [
          el('div', { class: 'l1' }, [
            el('span', { class: 'n', text: String(i + 1).padStart(2, '0') }),
            el('span', { class: 'title', text: a.title || a.type }),
            el('span', { class: 'tag', text: a.type, style: 'margin-left:auto' }),
          ]),
        ]);
        if (a.type === 'fill' || a.type === 'select') {
          const isParam = a.secret || !!a._param;
          const cb = input({ type: 'checkbox' });
          cb.checked = isParam;
          cb.disabled = !!a.secret;
          const name = input({ class: 'p-name', value: a._param || paramKey(a) });
          name.style.display = isParam ? '' : 'none';
          cb.addEventListener('change', () => { a._param = cb.checked ? name.value.trim() : null; name.style.display = cb.checked ? '' : 'none'; });
          name.addEventListener('input', () => { if (cb.checked) a._param = name.value.trim(); });
          row.appendChild(el('div', { class: 'l2' }, [
            el('code', { text: a.secret ? '•••••••• (секрет)' : (a.value || '—') }),
            el('label', { class: 'p-toggle' }, [cb, el('span', { text: 'параметр' })]),
          ]));
          row.appendChild(name);
        }
        stepsList.appendChild(row);
      });
    }

    function setRec(on) {
      R.recording = on;
      recDot.classList.toggle('on', on);
      recBtn.disabled = on;
      stopBtn.disabled = !on;
      drawSteps();
    }

    // транспорт
    const ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/recorder/ws');
    R.ws = ws;
    const send = o => { if (ws.readyState === 1) ws.send(JSON.stringify(o)); };
    ws.onmessage = ev => {
      const m = JSON.parse(ev.data);
      if (m.t === 'hello') send({ t: 'open', url: `/product/${vm.id}` });
      else if (m.t === 'ready') ph.textContent = 'Страница открыта, жду первый кадр…';
      else if (m.t === 'frame') {
        R.vw = m.w || R.vw; R.vh = m.h || R.vh;
        img.src = 'data:image/jpeg;base64,' + m.data;
        if (img.style.display !== 'block') { img.style.display = 'block'; ph.style.display = 'none'; }
      }
      else if (m.t === 'action') {
        const a = m.action;
        if (a.secret) a._param = paramKey(a);
        R.actions.push(a);
        drawSteps();
      }
      else if (m.t === 'action-update') { if (R.actions[m.index]) { R.actions[m.index].value = m.action.value; drawSteps(); } }
      else if (m.t === 'error') toast(m.message, 'err');
    };
    ws.onclose = () => { if (!root.classList.contains('hidden')) toast('Связь с браузером стенда потеряна', 'err'); };

    // ввод пользователя
    const coords = e => {
      const r = img.getBoundingClientRect();
      return { x: Math.round((e.clientX - r.left) / r.width * R.vw), y: Math.round((e.clientY - r.top) / r.height * R.vh) };
    };
    img.addEventListener('mousedown', e => { screen.focus(); send({ t: 'mouse', kind: 'mousePressed', ...coords(e), clickCount: e.detail || 1 }); e.preventDefault(); });
    img.addEventListener('mouseup', e => send({ t: 'mouse', kind: 'mouseReleased', ...coords(e), clickCount: e.detail || 1 }));
    let lastMove = 0;
    img.addEventListener('mousemove', e => { const n = Date.now(); if (n - lastMove < 60) return; lastMove = n; send({ t: 'mouse', kind: 'mouseMoved', ...coords(e), buttons: e.buttons }); });
    img.addEventListener('wheel', e => { e.preventDefault(); send({ t: 'mouse', kind: 'mouseWheel', ...coords(e), deltaX: e.deltaX, deltaY: e.deltaY }); }, { passive: false });
    img.addEventListener('contextmenu', e => e.preventDefault());
    screen.addEventListener('keydown', e => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'v') return;
      e.preventDefault();
      const plain = !e.ctrlKey && !e.metaKey;
      const text = plain && e.key.length === 1 ? e.key : (plain && e.key === 'Enter' ? '\r' : undefined);
      send({ t: 'key', kind: 'down', key: e.key, code: e.code, keyCode: e.keyCode, text, shift: e.shiftKey, ctrl: e.ctrlKey, alt: e.altKey, meta: e.metaKey });
    });
    screen.addEventListener('keyup', e => { e.preventDefault(); send({ t: 'key', kind: 'up', key: e.key, code: e.code, keyCode: e.keyCode }); });
    screen.addEventListener('paste', e => { const t = (e.clipboardData || window.clipboardData).getData('text'); if (t) { e.preventDefault(); send({ t: 'insert', text: t }); } });

    recBtn.addEventListener('click', () => { R.actions = []; send({ t: 'rec', on: true }); setRec(true); screen.focus(); });
    stopBtn.addEventListener('click', () => { send({ t: 'rec', on: false }); setRec(false); toast('Записано шагов: ' + R.actions.length); });
    closeBtn.addEventListener('click', closeRecorder);

    saveBtn.addEventListener('click', () => {
      const steps = [], params = [];
      for (const a of R.actions) {
        const s = { type: a.type, locator: a.locator, title: a.title };
        if (a.key) s.key = a.key;
        if (a.type === 'fill' || a.type === 'select') {
          if (a.secret || a._param) {
            const key = (a._param || paramKey(a)).trim();
            s.param = key;
            const existing = params.find(p => p.key === key);
              if (existing) { existing.secret = existing.secret || !!a.secret; if (existing.secret) existing.example = ''; }
              else params.push({ key, label: (a.title || '').replace(/^Заполнить «|»$/g, ''), example: a.secret ? '' : (a.value ?? ''), secret: !!a.secret });
          } else s.value = a.value;
        }
        steps.push(s);
      }
      const name = input({ value: scenario ? scenario.name : 'Настройка ' + vm.name });
      modal({
        title: 'Сохранить сценарий', sub: 'Значения, отмеченные как параметры, подставляются при каждом выполнении.',
        body: field('Название', name), okText: 'Сохранить',
        onOk: async () => {
          if (scenario) {
            const stages = scenario.stages.map(st => st.type === 'config' ? { ...st, steps } : st);
            await api.patch('scenarios/' + scenario.id, { stages, params, name: name.value.trim() });
          } else {
            await api.post('scenarios', {
              name: name.value.trim() || 'Сценарий', workspaceId: stand.workspaceId, params,
              stages: [{ id: 'st_conf', type: 'config', name: 'Первоначальная настройка', steps }],
            });
          }
          toast('Сценарий сохранён');
          closeRecorder();
          refresh();
        },
      });
    });

    function closeRecorder() {
      try { ws.close(); } catch (e) {}
      root.classList.add('hidden');
      root.innerHTML = '';
    }
    drawSteps();
  }

  // ── шестерёнка ──
  const gear = $('#gearMenu');
  $('#gearBtn').addEventListener('click', e => {
    e.stopPropagation();
    if (!gear.classList.contains('hidden')) { gear.classList.add('hidden'); return; }
    gear.innerHTML = '';
    const u = S.user || {};
    gear.appendChild(el('div', { class: 'who' }, [el('b', { text: u.displayName || u.name || '' }), el('span', { text: u.name || '' })]));
    gear.appendChild(el('button', { class: 'item', text: 'Тема: ' + (S.theme === 'dark' ? 'тёмная' : 'светлая'), onclick: () => {
      S.theme = S.theme === 'dark' ? 'light' : 'dark';
      document.documentElement.dataset.theme = S.theme;
      try { localStorage.setItem('rl_theme', S.theme); } catch (e) {}
      gear.classList.add('hidden');
    } }));
    gear.appendChild(el('button', { class: 'item', text: 'Сменить пароль', onclick: () => { gear.classList.add('hidden'); passwordModal(); } }));
    gear.appendChild(el('button', { class: 'item', text: 'Классический интерфейс', onclick: async () => { await api.post('ui', { mode: 'classic' }); location.reload(); } }));
    gear.appendChild(el('button', { class: 'item', text: 'Выйти', onclick: async () => { try { await api.post('auth/logout', {}); } catch (e) {} location.reload(); } }));
    gear.classList.remove('hidden');
  });
  document.addEventListener('click', e => { if (!gear.contains(e.target) && e.target.id !== 'gearBtn') gear.classList.add('hidden'); });

  function passwordModal() {
    const cur = input({ type: 'password', autocomplete: 'current-password' });
    const next = input({ type: 'password', autocomplete: 'new-password' });
    modal({
      title: 'Сменить пароль', sub: 'Минимум 8 символов.',
      body: el('div', {}, [field('Текущий пароль', cur), field('Новый пароль', next)]),
      okText: 'Сменить',
      onOk: async () => { await api.post('auth/password', { current: cur.value, next: next.value }); toast('Пароль изменён'); },
    });
  }

  // ── старт ──
  try { const t = localStorage.getItem('rl_theme'); if (t) { S.theme = t; document.documentElement.dataset.theme = t; } } catch (e) {}
  (async () => {
    try {
      const me = await api.get('auth/me');
      S.user = me; S.csrf = me.csrf;
      await refresh();
      connect();
    } catch (e) {
      showLogin();
    }
  })();
})();